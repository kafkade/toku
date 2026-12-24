//! Enrollment scenarios in a simulated world (#273, SC-001): devices with their own library,
//! one remote per iCloud account (with an atomic create-if-absent), and an iCloud Keychain per
//! account whose items reach each device only when delivered. The harness plays the app's
//! part exactly as `EnrollmentDriver` does: apply an event, act on the key change, run each
//! action against the simulated services, and feed its result back as the next event.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::Utc;
use toku_core::SyncKey;
use toku_core::crypto::recovery_kit;
use toku_core::crypto::{KeyCheck, verify_sync_key_check};
use toku_core::sync_enrollment::{
    AccountStatus, Action, Context, CreatedResult, Enrollment, Environment, Event, KeyChange,
    KeychainResult, PauseReason, RemoteResult, State, StepResult, random_id, transition,
};
use uuid::Uuid;

// ---------------------------------------------------------------------------------------------
// The world
// ---------------------------------------------------------------------------------------------

/// One synced library in an account's private database (the marker #275 stores).
#[derive(Debug, Clone, PartialEq, Eq)]
struct RemoteLibrary {
    library_id: Uuid,
    check_value: String,
}

/// One iCloud account: its remote and its Keychain.
#[derive(Debug, Default)]
struct Account {
    remote: Option<RemoteLibrary>,
    /// Every library ever created in this account (to assert "exactly one").
    created: Vec<Uuid>,
    /// Keychain items by `<environment>:<library>`, with the devices they've reached.
    keychain: BTreeMap<String, (Vec<u8>, BTreeSet<usize>)>,
    /// Changes devices sent to this account (the transport #274/#275 provides).
    received: Vec<String>,
}

#[derive(Debug)]
struct Device {
    enrollment: Enrollment,
    account: Option<String>,
    environment: Environment,
    books: BTreeSet<String>,
    pending_changes: Vec<String>,
    held_key: Option<SyncKey>,
    syncing: bool,
    kits_shown: usize,
    /// The kit text the reader saved when it was shown.
    saved_kit: Option<String>,
    /// Steps to skip (simulate a quit): the action loop stops after this many actions.
    quit_after_actions: Option<usize>,
}

#[derive(Default)]
struct World {
    accounts: HashMap<String, Account>,
    devices: Vec<Device>,
    /// When set, `look_remote` and `create_remote` fail (offline).
    remote_offline: bool,
    /// Deliver Keychain items to every device of the account right away.
    instant_keychain: bool,
    /// Devices that stop just before `create_remote` (to make two devices race).
    hold_create: BTreeSet<usize>,
    /// The `create_remote` each held device is waiting to run.
    held: HashMap<usize, Action>,
}

fn keychain_name(env: Environment, library: Uuid) -> String {
    format!("{}:{library}", env.as_str())
}

impl World {
    fn new() -> Self {
        Self {
            instant_keychain: true,
            ..Self::default()
        }
    }

    fn add_device(&mut self, account: Option<&str>, books: &[&str]) -> usize {
        if let Some(a) = account {
            self.accounts.entry(a.to_string()).or_default();
        }
        self.devices.push(Device {
            enrollment: Enrollment::default(),
            account: account.map(str::to_string),
            environment: Environment::Production,
            books: books.iter().map(|b| b.to_string()).collect(),
            pending_changes: Vec::new(),
            held_key: None,
            syncing: false,
            kits_shown: 0,
            saved_kit: None,
            quit_after_actions: None,
        });
        self.devices.len() - 1
    }

    /// Make every Keychain item of `device`'s account visible to it.
    fn deliver_keychain(&mut self, device: usize) {
        let Some(account) = self.devices[device].account.clone() else {
            return;
        };
        for (_, seen) in self
            .accounts
            .get_mut(&account)
            .unwrap()
            .keychain
            .values_mut()
        {
            seen.insert(device);
        }
    }

    fn sign_in(&mut self, device: usize, account: Option<&str>) {
        if let Some(a) = account {
            self.accounts.entry(a.to_string()).or_default();
        }
        self.devices[device].account = account.map(str::to_string);
    }

    /// The reader edits the library: a book and its pending change.
    fn edit(&mut self, device: usize, title: &str) {
        let d = &mut self.devices[device];
        d.books.insert(title.to_string());
        d.pending_changes.push(format!("add {title}"));
    }

    /// The transport: a syncing device sends its pending changes to its signed-in account.
    fn push(&mut self, device: usize) {
        let d = &self.devices[device];
        if !d.syncing {
            return;
        }
        if let Some(a) = d.account.clone() {
            let changes = d.pending_changes.clone();
            self.accounts.get_mut(&a).unwrap().received.extend(changes);
        }
    }

    /// The reader's action or an app lifecycle event, then every action it leads to.
    fn send(&mut self, device: usize, event: Event) {
        self.send_with_key(device, event, None);
    }

    fn send_with_key(&mut self, device: usize, event: Event, key: Option<SyncKey>) {
        self.drive(device, vec![(event, key)]);
    }

    /// Let a held device run its `create_remote` and carry on.
    fn release(&mut self, device: usize) {
        self.hold_create.remove(&device);
        let action = self.held.remove(&device).expect("device isn't held");
        let result = self
            .run(device, action)
            .expect("create_remote has a result");
        self.drive(device, vec![result]);
    }

    /// A relaunch: the process forgets the key it held.
    fn relaunch(&mut self, device: usize) {
        self.devices[device].held_key = None;
        self.send(device, Event::Refresh);
    }

    fn drive(&mut self, device: usize, start: Vec<(Event, Option<SyncKey>)>) {
        let mut queue = start;
        let mut actions_run = 0;
        while let Some((event, key)) = queue.pop() {
            let actions = self.apply(device, &event, key.as_ref());
            // Results are fed back in order: run the actions first-to-last, collecting events.
            let mut results = Vec::new();
            for action in actions {
                if let Some(limit) = self.devices[device].quit_after_actions
                    && actions_run >= limit
                {
                    self.devices[device].quit_after_actions = None;
                    return;
                }
                actions_run += 1;
                if matches!(action, Action::CreateRemote { .. })
                    && self.hold_create.contains(&device)
                {
                    self.held.insert(device, action);
                    return;
                }
                if let Some(result) = self.run(device, action) {
                    results.push(result);
                }
            }
            // Process the first result next (a stack, so reverse).
            results.reverse();
            queue.extend(results);
        }
    }

    fn apply(&mut self, device: usize, event: &Event, key: Option<&SyncKey>) -> Vec<Action> {
        let d = &mut self.devices[device];
        let ctx = Context {
            library_has_books: !d.books.is_empty(),
            fresh_library_id: random_id().unwrap(),
            fresh_attempt_id: random_id().unwrap(),
            now: Utc::now(),
        };
        let mut outcome = transition(&d.enrollment, event, &ctx, key);
        match outcome.key {
            KeyChange::Unchanged => {}
            KeyChange::GenerateNew => {
                let new_key = SyncKey::generate().unwrap();
                outcome.attach_new_key(&new_key).unwrap();
                d.held_key = Some(new_key);
            }
            KeyChange::Adopt => d.held_key = key.map(copy),
            KeyChange::Discard => d.held_key = None,
        }
        assert_invariants(&d.enrollment, &outcome.next, &outcome.actions);
        d.enrollment = outcome.next;
        outcome.actions
    }

    /// Run one action against the simulated services; its result, if any, as an event.
    fn run(&mut self, device: usize, action: Action) -> Option<(Event, Option<SyncKey>)> {
        let env = self.devices[device].environment;
        let account = self.devices[device].account.clone();
        match action {
            Action::CheckAccount => Some((
                match account {
                    Some(a) => Event::Account {
                        status: AccountStatus::Available,
                        account_id: Some(a),
                        environment: Some(env),
                    },
                    None => Event::Account {
                        status: AccountStatus::NoAccount,
                        account_id: None,
                        environment: None,
                    },
                },
                None,
            )),
            Action::LookRemote => {
                let remote = account
                    .as_ref()
                    .and_then(|a| self.accounts[a].remote.clone());
                let event = if self.remote_offline || account.is_none() {
                    Event::Remote {
                        result: RemoteResult::Failed,
                        library_id: None,
                        check_value: None,
                    }
                } else if let Some(r) = remote {
                    Event::Remote {
                        result: RemoteResult::Library,
                        library_id: Some(r.library_id),
                        check_value: Some(r.check_value),
                    }
                } else {
                    Event::Remote {
                        result: RemoteResult::None,
                        library_id: None,
                        check_value: None,
                    }
                };
                Some((event, None))
            }
            Action::LookupKey { library_id } => {
                let found = account.as_ref().and_then(|a| {
                    self.accounts[a]
                        .keychain
                        .get(&keychain_name(env, library_id))
                        .filter(|(_, seen)| seen.contains(&device))
                        .map(|(bytes, _)| SyncKey::from_exported_bytes(bytes).unwrap())
                });
                Some(match found {
                    Some(key) => (
                        Event::Keychain {
                            result: KeychainResult::Found,
                        },
                        Some(key),
                    ),
                    None => (
                        Event::Keychain {
                            result: KeychainResult::NotFound,
                        },
                        None,
                    ),
                })
            }
            Action::StoreKey { library_id } => {
                let instant = self.instant_keychain;
                let bytes = self.devices[device]
                    .held_key
                    .as_ref()
                    .expect("store_key without a held key")
                    .as_exported_bytes()
                    .to_vec();
                let account = account.expect("store_key without an account");
                let keychain = &mut self.accounts.get_mut(&account).unwrap().keychain;
                let mut seen: BTreeSet<usize> = [device].into();
                if instant {
                    seen.extend(0..self.devices.len());
                }
                keychain.insert(keychain_name(env, library_id), (bytes, seen));
                Some((
                    Event::KeyStored {
                        result: StepResult::Ok,
                    },
                    None,
                ))
            }
            Action::CreateRemote {
                library_id,
                check_value,
            } => {
                if self.remote_offline {
                    return Some((
                        Event::Created {
                            result: CreatedResult::Failed,
                            library_id: None,
                            check_value: None,
                        },
                        None,
                    ));
                }
                let acct = self
                    .accounts
                    .get_mut(&account.expect("no account"))
                    .unwrap();
                let event = match &acct.remote {
                    Some(existing) if existing.library_id == library_id => Event::Created {
                        result: CreatedResult::Created,
                        library_id: None,
                        check_value: None,
                    },
                    Some(existing) => Event::Created {
                        result: CreatedResult::Exists,
                        library_id: Some(existing.library_id),
                        check_value: Some(existing.check_value.clone()),
                    },
                    None => {
                        acct.remote = Some(RemoteLibrary {
                            library_id,
                            check_value,
                        });
                        acct.created.push(library_id);
                        Event::Created {
                            result: CreatedResult::Created,
                            library_id: None,
                            check_value: None,
                        }
                    }
                };
                Some((event, None))
            }
            Action::DeleteKey { library_id } => {
                if let Some(a) = account {
                    self.accounts
                        .get_mut(&a)
                        .unwrap()
                        .keychain
                        .remove(&keychain_name(env, library_id));
                }
                None
            }
            Action::ShowKit => {
                let d = &mut self.devices[device];
                d.kits_shown += 1;
                let key = d.held_key.as_ref().expect("show_kit without a key");
                d.saved_kit = Some(recovery_kit::encode(key));
                None
            }
            Action::StartSync => {
                self.devices[device].syncing = true;
                None
            }
            Action::StopSync => {
                self.devices[device].syncing = false;
                None
            }
        }
    }

    fn state(&self, device: usize) -> State {
        self.devices[device].enrollment.state
    }

    fn library(&self, device: usize) -> Option<Uuid> {
        self.devices[device].enrollment.library_id
    }

    fn libraries_created(&self, account: &str) -> usize {
        self.accounts[account].created.len()
    }
}

fn copy(key: &SyncKey) -> SyncKey {
    SyncKey::from_exported_bytes(key.as_exported_bytes()).unwrap()
}

/// Invariants from data-model.md, checked on every transition.
fn assert_invariants(before: &Enrollment, after: &Enrollment, actions: &[Action]) {
    // 4. Nothing is sent while not enrolled: start_sync only when entering `enrolled`.
    if actions.contains(&Action::StartSync) {
        assert_eq!(after.state, State::Enrolled, "start_sync outside enrolled");
    }
    if before.state == State::Enrolled && after.state != State::Enrolled {
        assert!(
            actions.contains(&Action::StopSync),
            "left enrolled without stop_sync"
        );
    }
    // 2. store_key comes before create_remote in the same batch.
    if let Some(create) = actions
        .iter()
        .position(|a| matches!(a, Action::CreateRemote { .. }))
    {
        assert!(
            !actions[create..]
                .iter()
                .any(|a| matches!(a, Action::StoreKey { .. })),
            "store_key after create_remote"
        );
    }
}

/// SC-001's end state: exactly one library per account that has one, and every device's books
/// and pending changes untouched.
fn assert_one_library_and_nothing_lost(world: &World, before: &[(BTreeSet<String>, Vec<String>)]) {
    for (name, account) in &world.accounts {
        assert!(
            account.created.len() <= 1,
            "{name} has {} libraries",
            account.created.len()
        );
    }
    for (i, (books, pending)) in before.iter().enumerate() {
        assert_eq!(&world.devices[i].books, books, "device {i} books changed");
        assert_eq!(
            &world.devices[i].pending_changes, pending,
            "device {i} pending changed"
        );
    }
}

fn snapshot(world: &World) -> Vec<(BTreeSet<String>, Vec<String>)> {
    world
        .devices
        .iter()
        .map(|d| (d.books.clone(), d.pending_changes.clone()))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Scenarios
// ---------------------------------------------------------------------------------------------

#[test]
fn turning_on_checks_the_account_first() {
    let mut world = World::new();
    let a = world.add_device(Some("alice"), &[]);
    world.remote_offline = true;
    world.send(a, Event::TurnOn);
    // Offline: checking, nothing created (FR-003).
    assert_eq!(world.state(a), State::Checking);
    assert_eq!(world.libraries_created("alice"), 0);
}

/// US1: one device turns on sync against an empty account.
#[test]
fn first_device_creates_one_library() {
    let mut world = World::new();
    let a = world.add_device(Some("alice"), &[]);
    let before = snapshot(&world);

    world.send(a, Event::TurnOn);
    assert_eq!(world.state(a), State::AwaitingKitConfirmation);
    assert_eq!(world.devices[a].kits_shown, 1);
    assert!(
        !world.devices[a].syncing,
        "no sync before the kit is confirmed (D3 A)"
    );

    world.send(a, Event::KitConfirmed);
    assert_eq!(world.state(a), State::Enrolled);
    assert!(world.devices[a].syncing);
    assert_eq!(world.libraries_created("alice"), 1);

    // The kit the reader kept decodes to the stored key, which belongs to the library.
    let remote = world.accounts["alice"].remote.clone().unwrap();
    assert_eq!(world.library(a), Some(remote.library_id));
    let kit = world.devices[a].saved_kit.clone().unwrap();
    let key = recovery_kit::decode(&kit).unwrap();
    assert_eq!(
        verify_sync_key_check(&key, &remote.library_id, &remote.check_value),
        KeyCheck::Verified
    );
    let stored = &world.accounts["alice"].keychain[&format!("production:{}", remote.library_id)];
    assert_eq!(stored.0, key.as_exported_bytes());
    assert_one_library_and_nothing_lost(&world, &before);
}

fn keychain_has(world: &World, account: &str, library: Uuid) -> bool {
    world.accounts[account]
        .keychain
        .contains_key(&format!("production:{library}"))
}

/// US2 (FR-005): two devices turn sync on at once against an empty account, in both orders.
#[test]
fn simultaneous_first_enrollment() {
    for first in [0, 1] {
        let mut world = World::new();
        let a = world.add_device(Some("alice"), &[]);
        let b = world.add_device(Some("alice"), &[]);
        let before = snapshot(&world);
        world.hold_create.extend([a, b]);
        world.send(a, Event::TurnOn);
        world.send(b, Event::TurnOn);
        // Both saw an empty account and stored their own key.
        assert_eq!(world.state(a), State::Creating);
        assert_eq!(world.state(b), State::Creating);
        let (winner, loser) = if first == 0 { (a, b) } else { (b, a) };
        let losing_attempt = world.library(loser).unwrap();
        world.release(winner);
        world.release(loser);

        assert_eq!(world.libraries_created("alice"), 1);
        let library = world.accounts["alice"].remote.clone().unwrap().library_id;
        assert_eq!(world.state(winner), State::AwaitingKitConfirmation);
        assert_eq!(world.state(loser), State::Enrolled);
        assert_eq!(world.library(loser), Some(library));
        assert!(
            !keychain_has(&world, "alice", losing_attempt),
            "the losing key was discarded"
        );
        assert_eq!(world.devices[loser].kits_shown, 0);
        world.send(winner, Event::KitConfirmed);
        assert_eq!(world.state(winner), State::Enrolled);
        assert_one_library_and_nothing_lost(&world, &before);
    }
}

/// US2: the key reaches the second device late; it waits and never creates a library.
#[test]
fn delayed_key_delivery() {
    let mut world = World::new();
    world.instant_keychain = false;
    let a = world.add_device(Some("alice"), &[]);
    let b = world.add_device(Some("alice"), &[]);
    let before = snapshot(&world);
    world.send(a, Event::TurnOn);
    world.send(a, Event::KitConfirmed);
    let library = world.library(a).unwrap();

    world.send(b, Event::TurnOn);
    assert_eq!(world.state(b), State::AwaitingKey);
    world.relaunch(b);
    world.send(b, Event::Refresh);
    assert_eq!(world.state(b), State::AwaitingKey);
    assert_eq!(world.libraries_created("alice"), 1);

    world.deliver_keychain(b);
    world.send(b, Event::Refresh);
    assert_eq!(world.state(b), State::Enrolled);
    assert_eq!(world.library(b), Some(library));
    assert!(world.devices[b].syncing);
    assert_one_library_and_nothing_lost(&world, &before);
}

/// US2 (R-11, FR-012): a device whose library holds books doesn't join.
#[test]
fn populated_join_refused() {
    let mut world = World::new();
    let a = world.add_device(Some("alice"), &[]);
    let b = world.add_device(Some("alice"), &["Dune", "Neuromancer"]);
    let before = snapshot(&world);
    world.send(a, Event::TurnOn);
    world.send(a, Event::KitConfirmed);
    let remote = world.accounts["alice"].remote.clone();

    world.send(b, Event::TurnOn);
    assert_eq!(world.state(b), State::JoinRefused);
    assert!(!world.devices[b].syncing);
    assert_eq!(world.accounts["alice"].remote, remote);
    assert_one_library_and_nothing_lost(&world, &before);
}

/// US2 (FR-014): quitting after any step resumes the same attempt on the next launch.
#[test]
fn interruption_after_each_step() {
    for quit_after in 0..=5 {
        let mut world = World::new();
        let a = world.add_device(Some("alice"), &[]);
        let before = snapshot(&world);
        world.devices[a].quit_after_actions = Some(quit_after);
        world.send(a, Event::TurnOn);
        world.relaunch(a);
        if world.state(a) == State::Checking {
            world.send(a, Event::Refresh);
        }
        assert_eq!(
            world.state(a),
            State::AwaitingKitConfirmation,
            "quit after {quit_after} actions"
        );
        assert_eq!(
            world.libraries_created("alice"),
            1,
            "quit after {quit_after}"
        );
        let remote = world.accounts["alice"].remote.clone().unwrap();
        let stored =
            &world.accounts["alice"].keychain[&format!("production:{}", remote.library_id)];
        let key = SyncKey::from_exported_bytes(&stored.0).unwrap();
        assert_eq!(
            verify_sync_key_check(&key, &remote.library_id, &remote.check_value),
            KeyCheck::Verified,
            "quit after {quit_after}"
        );
        world.send(a, Event::KitConfirmed);
        assert_eq!(world.state(a), State::Enrolled);
        assert_one_library_and_nothing_lost(&world, &before);
    }
}

/// The code the reader would type from `account`'s recovery kit for `library`.
fn typed_kit(world: &World, account: &str, library: Uuid) -> String {
    let (bytes, _) = &world.accounts[account].keychain[&format!("production:{library}")];
    recovery_kit::encode(&SyncKey::from_exported_bytes(bytes).unwrap())
}

/// US3 (FR-006, SC-003): a device that never gets the key from iCloud Keychain enrolls from the
/// typed kit, stores the key for later launches, and never creates a library.
#[test]
fn recover_with_kit_on_fresh_device() {
    let mut world = World::new();
    world.instant_keychain = false;
    let a = world.add_device(Some("alice"), &[]);
    let b = world.add_device(Some("alice"), &[]);
    let before = snapshot(&world);
    world.send(a, Event::TurnOn);
    world.send(a, Event::KitConfirmed);
    let library = world.library(a).unwrap();
    let code = typed_kit(&world, "alice", library)
        .to_lowercase()
        .replace('-', " ");

    world.send(b, Event::TurnOn);
    assert_eq!(world.state(b), State::AwaitingKey);
    let key = recovery_kit::decode(&code).unwrap();
    world.send_with_key(b, Event::KitEntered, Some(key));
    assert_eq!(world.state(b), State::Enrolled);
    assert_eq!(world.library(b), Some(library));
    assert!(world.devices[b].syncing);

    // The kit's key is in the Keychain for this device's next launch.
    world.relaunch(b);
    assert_eq!(world.state(b), State::Enrolled);
    assert_eq!(world.libraries_created("alice"), 1);
    assert_one_library_and_nothing_lost(&world, &before);
}

/// US3 (FR-006, FR-007): a mistyped kit fails to decode, so nothing reaches the device; a
/// valid kit for another library is rejected after verification. Neither changes anything.
#[test]
fn wrong_kit() {
    let mut world = World::new();
    world.instant_keychain = false;
    let a = world.add_device(Some("alice"), &[]);
    let b = world.add_device(Some("alice"), &[]);
    let elsewhere = world.add_device(Some("bob"), &[]);
    world.send(a, Event::TurnOn);
    world.send(a, Event::KitConfirmed);
    world.send(elsewhere, Event::TurnOn);
    world.send(elsewhere, Event::KitConfirmed);
    let library = world.library(a).unwrap();

    world.send(b, Event::TurnOn);
    let waiting = world.devices[b].enrollment.clone();
    let keychain = world.accounts["alice"].keychain.clone();

    // One changed character: decode rejects it before any event is sent.
    let mut code: Vec<char> = typed_kit(&world, "alice", library).chars().collect();
    code[7] = if code[7] == 'A' { 'B' } else { 'A' };
    let typo: String = code.into_iter().collect();
    assert!(matches!(
        recovery_kit::decode(&typo),
        Err(recovery_kit::KitError::Typo { .. })
    ));

    let bobs =
        recovery_kit::decode(&typed_kit(&world, "bob", world.library(elsewhere).unwrap())).unwrap();
    world.send_with_key(b, Event::KitEntered, Some(bobs));
    assert_eq!(world.devices[b].enrollment, waiting);
    assert!(world.devices[b].held_key.is_none());
    assert!(!world.devices[b].syncing);
    assert_eq!(world.accounts["alice"].keychain, keychain);
}

/// An enrolled device on `alice` with a book.
fn enrolled_world() -> (World, usize) {
    let mut world = World::new();
    let a = world.add_device(Some("alice"), &["Dune"]);
    world.send(a, Event::TurnOn);
    world.send(a, Event::KitConfirmed);
    assert_eq!(world.state(a), State::Enrolled);
    (world, a)
}

fn pause_reason(world: &World, device: usize) -> Option<PauseReason> {
    world.devices[device].enrollment.pause_reason
}

/// US4 (FR-010): signing out pauses with everything kept; signing back in resumes.
#[test]
fn sign_out_and_back_in() {
    let (mut world, a) = enrolled_world();
    let library = world.library(a);
    world.sign_in(a, None);
    world.send(a, Event::Refresh);
    assert_eq!(world.state(a), State::Paused);
    assert_eq!(
        pause_reason(&world, a),
        Some(PauseReason::AccountUnavailable)
    );
    assert!(!world.devices[a].syncing);
    world.edit(a, "Neuromancer");
    let before = snapshot(&world);

    world.sign_in(a, Some("alice"));
    world.relaunch(a);
    assert_eq!(world.state(a), State::Enrolled);
    assert_eq!(world.library(a), library);
    assert!(world.devices[a].syncing);
    world.push(a);
    assert!(
        world.accounts["alice"]
            .received
            .contains(&"add Neuromancer".to_string())
    );
    assert_eq!(world.libraries_created("alice"), 1);
    assert_one_library_and_nothing_lost(&world, &before);
}

/// US4 (FR-009, D4 B): another account pauses and gets nothing; only the reader's choice
/// starts a new library there, and the original library is untouched.
#[test]
fn other_account_new_library() {
    let (mut world, a) = enrolled_world();
    let alices = world.accounts["alice"].remote.clone();
    world.edit(a, "Neuromancer");
    let before = snapshot(&world);

    world.sign_in(a, Some("bob"));
    world.send(a, Event::Refresh);
    assert_eq!(world.state(a), State::Paused);
    assert_eq!(pause_reason(&world, a), Some(PauseReason::AccountChanged));
    assert_eq!(
        world.devices[a].enrollment.observed_account_id.as_deref(),
        Some("bob")
    );
    world.push(a);
    world.send(a, Event::Refresh);
    assert!(world.accounts["bob"].received.is_empty());
    assert!(world.accounts["bob"].remote.is_none());

    world.send(a, Event::StartNewLibrary);
    assert_eq!(world.state(a), State::AwaitingKitConfirmation);
    world.send(a, Event::KitConfirmed);
    assert_eq!(world.state(a), State::Enrolled);
    assert_eq!(world.libraries_created("bob"), 1);
    assert_ne!(world.library(a), alices.as_ref().map(|r| r.library_id));
    assert_eq!(world.accounts["alice"].remote, alices);
    assert_one_library_and_nothing_lost(&world, &before);
}

/// US4 (FR-009): the other environment pauses like another account; switching back resumes.
#[test]
fn account_or_environment_mismatch_pauses() {
    let (mut world, a) = enrolled_world();
    let before = snapshot(&world);
    world.devices[a].environment = Environment::Development;
    world.send(a, Event::Refresh);
    assert_eq!(world.state(a), State::Paused);
    assert_eq!(pause_reason(&world, a), Some(PauseReason::AccountChanged));
    assert!(!world.devices[a].syncing);

    world.devices[a].environment = Environment::Production;
    world.send(a, Event::Refresh);
    assert_eq!(world.state(a), State::Enrolled);
    assert_one_library_and_nothing_lost(&world, &before);
}

/// US4 (FR-013): a library deleted from iCloud pauses; the reader starts a new one with the
/// device's books.
#[test]
fn library_missing_then_start_new() {
    let (mut world, a) = enrolled_world();
    let old = world.library(a);
    let before = snapshot(&world);
    world.accounts.get_mut("alice").unwrap().remote = None;
    world.send(a, Event::Refresh);
    assert_eq!(world.state(a), State::Paused);
    assert_eq!(pause_reason(&world, a), Some(PauseReason::LibraryMissing));
    // Looking again doesn't create anything by itself.
    world.send(a, Event::Refresh);
    assert_eq!(world.state(a), State::Paused);
    assert_eq!(world.libraries_created("alice"), 1);

    world.send(a, Event::StartNewLibrary);
    world.send(a, Event::KitConfirmed);
    assert_eq!(world.state(a), State::Enrolled);
    assert_ne!(world.library(a), old);
    assert_eq!(world.libraries_created("alice"), 2);
    assert_eq!(world.devices[a].books, before[a].0);
    assert_eq!(world.devices[a].pending_changes, before[a].1);
}

/// US5 (FR-011): sync off keeps the binding and key; on again rejoins the same library with
/// the books edited meanwhile, and the edits are still pending.
#[test]
fn sync_off_and_on() {
    let (mut world, a) = enrolled_world();
    let library = world.library(a);
    world.send(a, Event::TurnOff);
    assert_eq!(world.state(a), State::Off);
    assert!(!world.devices[a].syncing);
    assert_eq!(world.library(a), library);
    assert!(keychain_has(&world, "alice", library.unwrap()));

    world.edit(a, "Neuromancer");
    world.push(a);
    assert!(world.accounts["alice"].received.is_empty());
    let before = snapshot(&world);
    world.relaunch(a);
    assert_eq!(world.state(a), State::Off);

    world.send(a, Event::TurnOn);
    assert_eq!(world.state(a), State::Enrolled);
    assert_eq!(world.library(a), library);
    assert_eq!(world.devices[a].kits_shown, 1);
    world.push(a);
    assert!(
        world.accounts["alice"]
            .received
            .contains(&"add Neuromancer".to_string())
    );
    assert_eq!(world.libraries_created("alice"), 1);
    assert_one_library_and_nothing_lost(&world, &before);
}

/// US5 with D2 A: turning off before confirming the kit, then on again, shows the kit again
/// for the same library instead of enrolling without a kept kit.
#[test]
fn sync_off_before_confirming_the_kit() {
    let mut world = World::new();
    let a = world.add_device(Some("alice"), &["Dune"]);
    let before = snapshot(&world);
    world.send(a, Event::TurnOn);
    assert_eq!(world.state(a), State::AwaitingKitConfirmation);
    let library = world.library(a);
    world.send(a, Event::TurnOff);
    world.relaunch(a);

    world.send(a, Event::TurnOn);
    assert_eq!(world.state(a), State::AwaitingKitConfirmation);
    assert_eq!(world.library(a), library);
    assert_eq!(world.devices[a].kits_shown, 2);
    world.send(a, Event::KitConfirmed);
    assert_eq!(world.state(a), State::Enrolled);
    assert_eq!(world.libraries_created("alice"), 1);
    assert_one_library_and_nothing_lost(&world, &before);
}
