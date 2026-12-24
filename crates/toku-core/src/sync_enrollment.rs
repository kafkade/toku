//! Sync enrollment: the state machine that decides how a device joins or creates the one synced
//! library for its iCloud account (#273; spec `specs/002-sync-key-enrollment/`, ADR-019).
//!
//! The machine is pure. The app reports what it observed or what the reader did as an
//! [`Event`]; [`transition`] returns the next [`Enrollment`] plus the [`Action`]s the app must
//! perform next (check the account, look at the remote, read or store the Keychain item, …),
//! whose results come back as events. The app never decides whether to create a library.
//!
//! Key material never appears in states, events, actions, or their JSON: keys travel beside the
//! event (a Keychain read or a decoded kit) and [`Outcome::key`] says what the caller must do
//! with the key it holds ([`KeyChange`]).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::TokuError;
use crate::crypto::{KeyCheck, SyncKey, make_sync_key_check, verify_sync_key_check};

/// Where a device is in enrollment. Persisted (`data-model.md` *Enrollment state.state*).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Sync is off. A kept `library_id` is the last library this device was bound to.
    Off,
    /// The reader turned sync on; the account and the remote are being looked at.
    Checking,
    /// Creating a new library (key stored, then the remote created).
    Creating,
    /// Created; waiting for the reader to confirm they kept the recovery kit (D3 A).
    AwaitingKitConfirmation,
    /// Bound to a library with a verified key; syncing.
    Enrolled,
    /// The account has a library; waiting for its key from iCloud Keychain or a kit.
    AwaitingKey,
    /// The account has a library and this one holds books (R-11).
    JoinRefused,
    /// Bound, but not syncing (see [`PauseReason`]).
    Paused,
}

impl State {
    /// The persisted name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Checking => "checking",
            Self::Creating => "creating",
            Self::AwaitingKitConfirmation => "awaiting_kit_confirmation",
            Self::Enrolled => "enrolled",
            Self::AwaitingKey => "awaiting_key",
            Self::JoinRefused => "join_refused",
            Self::Paused => "paused",
        }
    }

    /// Parse a persisted name.
    pub fn parse(value: &str) -> Result<Self, TokuError> {
        Ok(match value {
            "off" => Self::Off,
            "checking" => Self::Checking,
            "creating" => Self::Creating,
            "awaiting_kit_confirmation" => Self::AwaitingKitConfirmation,
            "enrolled" => Self::Enrolled,
            "awaiting_key" => Self::AwaitingKey,
            "join_refused" => Self::JoinRefused,
            "paused" => Self::Paused,
            other => {
                return Err(TokuError::Config(format!(
                    "unknown enrollment state {other}"
                )));
            }
        })
    }

    /// Every state, for exhaustive tests.
    pub const ALL: [State; 8] = [
        Self::Off,
        Self::Checking,
        Self::Creating,
        Self::AwaitingKitConfirmation,
        Self::Enrolled,
        Self::AwaitingKey,
        Self::JoinRefused,
        Self::Paused,
    ];
}

/// Why a bound device isn't syncing (`data-model.md` *Enrollment state.pause_reason*).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    AccountUnavailable,
    AccountChanged,
    LibraryMissing,
}

impl PauseReason {
    /// The persisted name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AccountUnavailable => "account_unavailable",
            Self::AccountChanged => "account_changed",
            Self::LibraryMissing => "library_missing",
        }
    }

    /// Parse a persisted name.
    pub fn parse(value: &str) -> Result<Self, TokuError> {
        Ok(match value {
            "account_unavailable" => Self::AccountUnavailable,
            "account_changed" => Self::AccountChanged,
            "library_missing" => Self::LibraryMissing,
            other => return Err(TokuError::Config(format!("unknown pause reason {other}"))),
        })
    }
}

/// The CloudKit environment a build uses (`data-model.md` *Enrollment binding.environment*).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Environment {
    Development,
    Production,
}

impl Environment {
    /// The persisted name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Development => "development",
            Self::Production => "production",
        }
    }

    /// Parse a persisted name.
    pub fn parse(value: &str) -> Result<Self, TokuError> {
        Ok(match value {
            "development" => Self::Development,
            "production" => Self::Production,
            other => return Err(TokuError::Config(format!("unknown environment {other}"))),
        })
    }
}

/// A device's enrollment, as persisted (`data-model.md` *Enrollment state*). Holds no key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enrollment {
    pub state: State,
    /// The bound library; while [`State::Off`], the last library this device was bound to.
    pub library_id: Option<Uuid>,
    pub account_id: Option<String>,
    pub environment: Option<Environment>,
    /// The bound library's check value (to verify keys offline).
    pub check_value: Option<String>,
    /// A creation attempt in progress.
    pub attempt_id: Option<Uuid>,
    pub kit_confirmed_at: Option<DateTime<Utc>>,
    pub pause_reason: Option<PauseReason>,
    /// The other account seen while paused for [`PauseReason::AccountChanged`].
    pub observed_account_id: Option<String>,
}

impl Default for Enrollment {
    /// No row: sync has never been on (R-01).
    fn default() -> Self {
        Self {
            state: State::Off,
            library_id: None,
            account_id: None,
            environment: None,
            check_value: None,
            attempt_id: None,
            kit_confirmed_at: None,
            pause_reason: None,
            observed_account_id: None,
        }
    }
}

/// What the app reports: an observation or the reader's action. JSON per
/// `contracts/enrollment-ffi.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    TurnOn,
    Account {
        status: AccountStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        environment: Option<Environment>,
    },
    Remote {
        result: RemoteResult,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        library_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check_value: Option<String>,
    },
    /// A Keychain read; `found` comes with the key beside the event.
    Keychain {
        result: KeychainResult,
    },
    KeyStored {
        result: StepResult,
    },
    Created {
        result: CreatedResult,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        library_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check_value: Option<String>,
    },
    /// A decoded recovery kit; the key comes beside the event.
    KitEntered,
    KitConfirmed,
    StartNewLibrary,
    TurnOff,
    Refresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountStatus {
    Available,
    NoAccount,
    Restricted,
    TemporarilyUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteResult {
    /// A completed look found no toku library.
    None,
    Library,
    /// The look didn't complete (network, quota, partial). Never treated as `none` (FR-003).
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeychainResult {
    Found,
    NotFound,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepResult {
    Ok,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CreatedResult {
    Created,
    Exists,
    Failed,
}

/// What the app must do next, in order; each result comes back as an [`Event`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    CheckAccount,
    LookRemote,
    LookupKey {
        library_id: Uuid,
    },
    /// Write the held key into the Keychain item for this library.
    StoreKey {
        library_id: Uuid,
    },
    /// Atomic create-if-absent of the remote library marker (#275).
    CreateRemote {
        library_id: Uuid,
        check_value: String,
    },
    DeleteKey {
        library_id: Uuid,
    },
    ShowKit,
    StartSync,
    StopSync,
}

/// Why the device is where it is, for the app to put into words (FR-018).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    NotEnrolled,
    Checking,
    IcloudUnreachable,
    Creating,
    ConfirmKit,
    Syncing,
    WaitingForKey,
    KeyBelongsToOtherLibrary,
    KitTypo,
    KitNewerVersion,
    KitWrongLibrary,
    LibraryHasBooks,
    AccountUnavailable,
    AccountChanged,
    LibraryMissing,
    KeychainFailed,
}

/// What the reader can do in a state (FR-018).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserAction {
    TurnOn,
    TurnOff,
    EnterKit,
    ConfirmKit,
    StartNewLibrary,
    Retry,
}

/// What the caller must do with the key it holds for this library database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyChange {
    /// Keep whatever is held.
    Unchanged,
    /// Generate a new key for the new library, then call [`Outcome::attach_new_key`].
    GenerateNew,
    /// The key that came with the event is now the held key.
    Adopt,
    /// Forget the held key.
    Discard,
}

/// Facts about the library database the machine needs but doesn't own.
#[derive(Debug, Clone, Copy)]
pub struct Context {
    /// The library holds at least one non-deleted book.
    pub library_has_books: bool,
    /// Ids to use if this transition creates a library (callers pass fresh random ids).
    pub fresh_library_id: Uuid,
    pub fresh_attempt_id: Uuid,
    pub now: DateTime<Utc>,
}

/// The result of one transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub next: Enrollment,
    pub actions: Vec<Action>,
    pub reason: Reason,
    pub user_actions: Vec<UserAction>,
    pub key: KeyChange,
}

impl Outcome {
    /// For [`KeyChange::GenerateNew`]: record the new key's check value for the new library.
    pub fn attach_new_key(&mut self, key: &SyncKey) -> Result<(), TokuError> {
        let library_id = self
            .next
            .library_id
            .ok_or_else(|| TokuError::Config("no library to attach a key to".into()))?;
        self.next.check_value = Some(make_sync_key_check(key, &library_id)?);
        Ok(())
    }
}

/// A random (version 4) id for a new library or creation attempt, from the OS CSPRNG.
pub fn random_id() -> Result<Uuid, TokuError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|e| TokuError::Crypto(format!("os rng failed for an id: {e}")))?;
    Ok(uuid::Builder::from_random_bytes(bytes).into_uuid())
}

/// The reason and the reader's choices for a persisted state (FR-018).
pub fn describe(enrollment: &Enrollment) -> (Reason, Vec<UserAction>) {
    use UserAction as U;
    match enrollment.state {
        State::Off => (Reason::NotEnrolled, vec![U::TurnOn]),
        State::Checking => (Reason::Checking, vec![U::TurnOff, U::Retry]),
        State::Creating => (Reason::Creating, vec![U::TurnOff, U::Retry]),
        State::AwaitingKitConfirmation => (Reason::ConfirmKit, vec![U::ConfirmKit]),
        State::Enrolled => (Reason::Syncing, vec![U::TurnOff]),
        State::AwaitingKey => (Reason::WaitingForKey, vec![U::EnterKit, U::TurnOff]),
        State::JoinRefused => (Reason::LibraryHasBooks, vec![U::TurnOff]),
        State::Paused => match enrollment.pause_reason {
            Some(PauseReason::AccountChanged) => {
                (Reason::AccountChanged, vec![U::StartNewLibrary, U::TurnOff])
            }
            Some(PauseReason::LibraryMissing) => {
                (Reason::LibraryMissing, vec![U::StartNewLibrary, U::TurnOff])
            }
            Some(PauseReason::AccountUnavailable) | None => {
                (Reason::AccountUnavailable, vec![U::TurnOff, U::Retry])
            }
        },
    }
}

/// Apply one event. `key` is the key that came with the event (a Keychain read or a decoded
/// kit), if any. Events a state doesn't handle leave it unchanged with no actions.
pub fn transition(
    current: &Enrollment,
    event: &Event,
    ctx: &Context,
    key: Option<&SyncKey>,
) -> Outcome {
    use State as S;
    match (current.state, event) {
        // -- turning on ---------------------------------------------------------------------
        (S::Off, Event::TurnOn) => {
            let mut next = current.clone();
            next.state = S::Checking;
            outcome(next, vec![Action::CheckAccount], KeyChange::Unchanged)
        }
        (S::Checking, Event::Refresh) => outcome(
            current.clone(),
            vec![Action::CheckAccount],
            KeyChange::Unchanged,
        ),
        (
            S::Checking,
            Event::Account {
                status,
                account_id,
                environment,
            },
        ) => match (status, account_id, environment) {
            (AccountStatus::Available, Some(account), Some(env)) => {
                let mut next = current.clone();
                next.account_id = Some(account.clone());
                next.environment = Some(*env);
                outcome(next, vec![Action::LookRemote], KeyChange::Unchanged)
            }
            _ => unchanged(current).because(Reason::AccountUnavailable),
        },
        (
            S::Checking,
            Event::Remote {
                result: RemoteResult::Failed,
                ..
            },
        ) => unchanged(current).because(Reason::IcloudUnreachable),
        (
            S::Checking,
            Event::Remote {
                result: RemoteResult::None,
                ..
            },
        ) if current.account_id.is_some() && current.environment.is_some() => {
            let mut next = current.clone();
            next.state = S::Creating;
            next.library_id = Some(ctx.fresh_library_id);
            next.attempt_id = Some(ctx.fresh_attempt_id);
            next.check_value = None;
            next.kit_confirmed_at = None;
            next.pause_reason = None;
            next.observed_account_id = None;
            let actions = vec![Action::StoreKey {
                library_id: ctx.fresh_library_id,
            }];
            outcome(next, actions, KeyChange::GenerateNew)
        }

        // The account already has a library: join it (empty, or the library this device was
        // last bound to) or refuse (this library holds books; R-11).
        (
            S::Checking,
            Event::Remote {
                result: RemoteResult::Library,
                library_id: Some(library_id),
                check_value: Some(check_value),
            },
        ) if current.account_id.is_some() => {
            join(current, *library_id, check_value, ctx, Vec::new())
        }

        // -- creating ------------------------------------------------------------------------
        (
            S::Creating,
            Event::KeyStored {
                result: StepResult::Ok,
            },
        ) => match (current.library_id, &current.check_value) {
            (Some(library_id), Some(check_value)) => outcome(
                current.clone(),
                vec![Action::CreateRemote {
                    library_id,
                    check_value: check_value.clone(),
                }],
                KeyChange::Unchanged,
            ),
            _ => unchanged(current),
        },
        (
            S::Creating,
            Event::KeyStored {
                result: StepResult::Failed,
            },
        )
        | (
            S::Creating,
            Event::Keychain {
                result: KeychainResult::Failed,
            },
        ) => unchanged(current).because(Reason::KeychainFailed),
        (
            S::Creating,
            Event::Created {
                result: CreatedResult::Created,
                ..
            },
        ) => {
            let mut next = current.clone();
            next.state = S::AwaitingKitConfirmation;
            outcome(next, vec![Action::ShowKit], KeyChange::Unchanged)
        }
        // Another device created the account's library first (FR-005): discard this
        // attempt's key and join the winner.
        (
            S::Creating,
            Event::Created {
                result: CreatedResult::Exists,
                library_id: Some(library_id),
                check_value: Some(check_value),
            },
        ) => lose_race(current, *library_id, check_value, ctx),
        (
            S::Creating,
            Event::Created {
                result: CreatedResult::Failed,
                ..
            },
        )
        | (
            S::Creating,
            Event::Remote {
                result: RemoteResult::Failed,
                ..
            },
        ) => unchanged(current).because(Reason::IcloudUnreachable),
        // An interrupted attempt (FR-014): get the key back, then look before publishing.
        (S::Creating, Event::Refresh) => match current.library_id {
            Some(library_id) => outcome(
                current.clone(),
                vec![Action::LookupKey { library_id }],
                KeyChange::Unchanged,
            ),
            None => unchanged(current),
        },
        (
            S::Creating,
            Event::Keychain {
                result: KeychainResult::Found,
            },
        ) if verifies(key, current) => {
            outcome(current.clone(), vec![Action::LookRemote], KeyChange::Adopt)
        }
        (S::Creating, Event::Keychain { .. }) => match current.library_id {
            // Never stored (or not this attempt's key): a new key for the same library.
            Some(library_id) => {
                let mut next = current.clone();
                next.check_value = None;
                outcome(
                    next,
                    vec![Action::StoreKey { library_id }],
                    KeyChange::GenerateNew,
                )
            }
            None => unchanged(current),
        },
        (
            S::Creating,
            Event::Remote {
                result: RemoteResult::None,
                ..
            },
        ) => match (current.library_id, &current.check_value) {
            (Some(library_id), Some(check_value)) => outcome(
                current.clone(),
                vec![Action::CreateRemote {
                    library_id,
                    check_value: check_value.clone(),
                }],
                KeyChange::Unchanged,
            ),
            _ => unchanged(current),
        },
        (
            S::Creating,
            Event::Remote {
                result: RemoteResult::Library,
                library_id: Some(remote_id),
                ..
            },
        ) if current.library_id == Some(*remote_id) => {
            let mut next = current.clone();
            next.state = S::AwaitingKitConfirmation;
            outcome(next, vec![Action::ShowKit], KeyChange::Unchanged)
        }

        (
            S::Creating,
            Event::Remote {
                result: RemoteResult::Library,
                library_id: Some(library_id),
                check_value: Some(check_value),
            },
        ) => lose_race(current, *library_id, check_value, ctx),

        // -- waiting for the key (iCloud Keychain or the kit) -----------------------------
        (
            S::AwaitingKey,
            Event::Keychain {
                result: KeychainResult::Found,
            },
        ) => {
            if verifies(key, current) {
                enroll(current, Vec::new())
            } else {
                unchanged(current).because(Reason::KeyBelongsToOtherLibrary)
            }
        }
        (
            S::AwaitingKey,
            Event::Keychain {
                result: KeychainResult::Failed,
            },
        ) => unchanged(current).because(Reason::KeychainFailed),
        // The reader typed the kit (decode already caught typos and newer formats): store and
        // use the key only if it opens this library's check value (FR-006, FR-007).
        (S::AwaitingKey, Event::KitEntered) => {
            match (key, current.library_id, &current.check_value) {
                (Some(key), Some(library_id), Some(check_value)) => {
                    match verify_sync_key_check(key, &library_id, check_value) {
                        KeyCheck::Verified => {
                            enroll(current, vec![Action::StoreKey { library_id }])
                        }
                        KeyCheck::NewerVersion => {
                            unchanged(current).because(Reason::KitNewerVersion)
                        }
                        KeyCheck::Mismatch => unchanged(current).because(Reason::KitWrongLibrary),
                    }
                }
                _ => unchanged(current),
            }
        }

        // -- the recovery kit (D2 A, D3 A) -------------------------------------------------
        (S::AwaitingKitConfirmation, Event::KitConfirmed) => {
            let mut next = current.clone();
            next.state = S::Enrolled;
            next.kit_confirmed_at = Some(ctx.now);
            next.attempt_id = None;
            outcome(next, vec![Action::StartSync], KeyChange::Unchanged)
        }
        (S::AwaitingKitConfirmation, Event::Refresh) => match current.library_id {
            Some(library_id) => outcome(
                current.clone(),
                vec![Action::LookupKey { library_id }],
                KeyChange::Unchanged,
            ),
            None => unchanged(current),
        },
        (
            S::AwaitingKitConfirmation,
            Event::Keychain {
                result: KeychainResult::Found,
            },
        ) if verifies(key, current) => {
            outcome(current.clone(), vec![Action::ShowKit], KeyChange::Adopt)
        }
        (S::AwaitingKitConfirmation, Event::Keychain { .. }) => {
            unchanged(current).because(Reason::KeychainFailed)
        }

        // -- looking again while bound (FR-009, FR-010, FR-013, FR-014) ---------------------
        // Refresh checks the account, then the remote, then (when waiting) the Keychain.
        (S::Enrolled | S::AwaitingKey | S::Paused, Event::Refresh) => outcome(
            current.clone(),
            vec![Action::CheckAccount],
            KeyChange::Unchanged,
        ),
        // A refused join is looked at afresh (the reader may have removed the books).
        (S::JoinRefused, Event::Refresh) => {
            let mut next = current.clone();
            next.state = S::Checking;
            outcome(next, vec![Action::CheckAccount], KeyChange::Unchanged)
        }
        (
            S::Enrolled | S::AwaitingKey | S::Paused,
            Event::Account {
                status,
                account_id,
                environment,
            },
        ) => match (status, account_id, environment) {
            (AccountStatus::Available, Some(account), Some(env))
                if current.account_id.as_deref() == Some(account.as_str())
                    && current.environment == Some(*env) =>
            {
                outcome(
                    current.clone(),
                    vec![Action::LookRemote],
                    KeyChange::Unchanged,
                )
            }
            // Another account, or this account in the other environment (FR-009, D4 B).
            (AccountStatus::Available, Some(account), Some(_)) => {
                pause(current, PauseReason::AccountChanged, Some(account.clone()))
            }
            _ => pause(current, PauseReason::AccountUnavailable, None),
        },
        (
            S::Enrolled | S::AwaitingKey | S::Paused,
            Event::Remote {
                result: RemoteResult::Failed,
                ..
            },
        ) => unchanged(current).because(Reason::IcloudUnreachable),
        (
            S::Enrolled,
            Event::Remote {
                result: RemoteResult::Library,
                library_id: Some(library_id),
                ..
            },
        ) if current.library_id == Some(*library_id) => unchanged(current),
        // The account's library is still there: wait for its key again (rejoin).
        (
            S::AwaitingKey | S::Paused,
            Event::Remote {
                result: RemoteResult::Library,
                library_id: Some(library_id),
                check_value: Some(check_value),
            },
        ) if current.library_id == Some(*library_id) => {
            join(current, *library_id, check_value, ctx, Vec::new())
        }
        // The library this device waited for was replaced before it ever synced: wait for the
        // new one instead (or refuse if this library holds books).
        (
            S::AwaitingKey,
            Event::Remote {
                result: RemoteResult::Library,
                library_id: Some(library_id),
                check_value: Some(check_value),
            },
        ) => {
            let mut base = current.clone();
            base.library_id = None;
            base.check_value = None;
            join(&base, *library_id, check_value, ctx, Vec::new())
        }
        // A creation that was paused before it was published: resume the same attempt.
        (
            S::Paused,
            Event::Remote {
                result: RemoteResult::None,
                ..
            },
        ) if unconfirmed_creation(current) => resume_creation(current),
        // The bound library is gone or replaced (FR-013): pause; the reader chooses.
        (
            S::Enrolled | S::AwaitingKey | S::Paused,
            Event::Remote {
                result: RemoteResult::None | RemoteResult::Library,
                ..
            },
        ) => pause(current, PauseReason::LibraryMissing, None),

        // Only by the reader's choice (D4 B, FR-013): forget the binding and look afresh; a new
        // library is created only if the account then has none (invariant 1).
        (S::Paused, Event::StartNewLibrary)
            if matches!(
                current.pause_reason,
                Some(PauseReason::LibraryMissing | PauseReason::AccountChanged)
            ) =>
        {
            let next = Enrollment {
                state: S::Checking,
                ..Enrollment::default()
            };
            outcome(next, vec![Action::CheckAccount], KeyChange::Discard)
        }

        // -- turning off (FR-011) ----------------------------------------------------------
        // Keeps the binding as the last bound library and the key in the Keychain.
        (state, Event::TurnOff) if state != S::Off => {
            let mut next = current.clone();
            next.state = S::Off;
            next.pause_reason = None;
            next.observed_account_id = None;
            outcome(next, vec![Action::StopSync], KeyChange::Discard)
        }

        _ => unchanged(current),
    }
}

/// Pause with `reason`, stopping sync; local data and pending changes stay (FR-010).
fn pause(current: &Enrollment, reason: PauseReason, observed: Option<String>) -> Outcome {
    let mut next = current.clone();
    next.state = State::Paused;
    next.pause_reason = Some(reason);
    next.observed_account_id = observed;
    outcome(next, vec![Action::StopSync], KeyChange::Unchanged)
}

/// This device created its library and the reader hasn't confirmed the kit yet.
fn unconfirmed_creation(current: &Enrollment) -> bool {
    current.attempt_id.is_some() && current.kit_confirmed_at.is_none()
}

/// Continue an unconfirmed creation: get its key back, then look (FR-014; D2 A, the kit is
/// still shown until confirmed).
fn resume_creation(current: &Enrollment) -> Outcome {
    match current.library_id {
        Some(library_id) => {
            let mut next = current.clone();
            next.state = State::Creating;
            next.pause_reason = None;
            next.observed_account_id = None;
            outcome(
                next,
                vec![Action::LookupKey { library_id }],
                KeyChange::Unchanged,
            )
        }
        None => unchanged(current),
    }
}

/// Join the account's library `library_id`, or refuse when this library holds books and isn't
/// rejoining the library it was last bound to. `first` actions run before the lookup.
fn join(
    current: &Enrollment,
    library_id: Uuid,
    check_value: &str,
    ctx: &Context,
    first: Vec<Action>,
) -> Outcome {
    let rejoining = current.library_id == Some(library_id);
    if rejoining && unconfirmed_creation(current) && first.is_empty() {
        return resume_creation(current);
    }
    let mut next = current.clone();
    next.attempt_id = None;
    next.pause_reason = None;
    next.observed_account_id = None;
    if ctx.library_has_books && !rejoining {
        next.state = State::JoinRefused;
        return outcome(next, first, KeyChange::Unchanged);
    }
    next.state = State::AwaitingKey;
    next.library_id = Some(library_id);
    next.check_value = Some(check_value.to_string());
    let mut actions = first;
    actions.push(Action::LookupKey { library_id });
    outcome(next, actions, KeyChange::Unchanged)
}

/// A creation attempt lost to `library_id`: delete this attempt's key, then join or refuse.
fn lose_race(current: &Enrollment, library_id: Uuid, check_value: &str, ctx: &Context) -> Outcome {
    let mut first = Vec::new();
    if let Some(own) = current.library_id {
        first.push(Action::DeleteKey { library_id: own });
    }
    // The losing attempt's identity was never a library this device was bound to.
    let mut base = current.clone();
    base.library_id = None;
    base.check_value = None;
    let mut lost = join(&base, library_id, check_value, ctx, first);
    lost.key = KeyChange::Discard;
    lost
}

/// Bound to the library with a verified key: start syncing with the adopted key.
fn enroll(current: &Enrollment, first: Vec<Action>) -> Outcome {
    let mut next = current.clone();
    next.state = State::Enrolled;
    next.attempt_id = None;
    next.pause_reason = None;
    next.observed_account_id = None;
    let mut actions = first;
    actions.push(Action::StartSync);
    outcome(next, actions, KeyChange::Adopt)
}

/// The key that came with the event belongs to the current library (FR-006).
fn verifies(key: Option<&SyncKey>, current: &Enrollment) -> bool {
    match (key, current.library_id, &current.check_value) {
        (Some(key), Some(library_id), Some(check_value)) => {
            verify_sync_key_check(key, &library_id, check_value) == KeyCheck::Verified
        }
        _ => false,
    }
}

impl Outcome {
    /// The same outcome with an event-specific reason.
    fn because(mut self, reason: Reason) -> Self {
        self.reason = reason;
        self
    }
}

fn outcome(next: Enrollment, actions: Vec<Action>, key: KeyChange) -> Outcome {
    let (reason, user_actions) = describe(&next);
    Outcome {
        next,
        actions,
        reason,
        user_actions,
        key,
    }
}

fn unchanged(current: &Enrollment) -> Outcome {
    outcome(current.clone(), Vec::new(), KeyChange::Unchanged)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn ctx() -> Context {
        Context {
            library_has_books: false,
            fresh_library_id: Uuid::from_bytes([7; 16]),
            fresh_attempt_id: Uuid::from_bytes([8; 16]),
            now: DateTime::parse_from_rfc3339("2026-12-22T10:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
        }
    }

    fn in_state(state: State) -> Enrollment {
        Enrollment {
            state,
            ..Enrollment::default()
        }
    }

    #[test]
    fn events_serialize_as_the_ffi_contract() {
        let cases = [
            (Event::TurnOn, r#"{"type":"turn_on"}"#),
            (
                Event::Account {
                    status: AccountStatus::Available,
                    account_id: Some("_abc".into()),
                    environment: Some(Environment::Production),
                },
                r#"{"type":"account","status":"available","account_id":"_abc","environment":"production"}"#,
            ),
            (
                Event::Account {
                    status: AccountStatus::NoAccount,
                    account_id: None,
                    environment: None,
                },
                r#"{"type":"account","status":"no_account"}"#,
            ),
            (
                Event::Remote {
                    result: RemoteResult::None,
                    library_id: None,
                    check_value: None,
                },
                r#"{"type":"remote","result":"none"}"#,
            ),
            (
                Event::Keychain {
                    result: KeychainResult::NotFound,
                },
                r#"{"type":"keychain","result":"not_found"}"#,
            ),
            (
                Event::KeyStored {
                    result: StepResult::Ok,
                },
                r#"{"type":"key_stored","result":"ok"}"#,
            ),
            (
                Event::Created {
                    result: CreatedResult::Exists,
                    library_id: Some(Uuid::nil()),
                    check_value: Some("kc1.x".into()),
                },
                r#"{"type":"created","result":"exists","library_id":"00000000-0000-0000-0000-000000000000","check_value":"kc1.x"}"#,
            ),
            (Event::KitEntered, r#"{"type":"kit_entered"}"#),
            (Event::KitConfirmed, r#"{"type":"kit_confirmed"}"#),
            (Event::StartNewLibrary, r#"{"type":"start_new_library"}"#),
            (Event::TurnOff, r#"{"type":"turn_off"}"#),
            (Event::Refresh, r#"{"type":"refresh"}"#),
        ];
        for (event, json) in cases {
            assert_eq!(serde_json::to_string(&event).unwrap(), json);
            assert_eq!(serde_json::from_str::<Event>(json).unwrap(), event);
        }
        assert!(serde_json::from_str::<Event>(r#"{"type":"explode"}"#).is_err());
    }

    #[test]
    fn actions_serialize_as_the_ffi_contract() {
        let id = Uuid::nil();
        let cases = [
            (
                Action::CheckAccount,
                r#"{"type":"check_account"}"#.to_string(),
            ),
            (Action::LookRemote, r#"{"type":"look_remote"}"#.to_string()),
            (
                Action::LookupKey { library_id: id },
                format!(r#"{{"type":"lookup_key","library_id":"{id}"}}"#),
            ),
            (
                Action::CreateRemote {
                    library_id: id,
                    check_value: "kc1.x".into(),
                },
                format!(r#"{{"type":"create_remote","library_id":"{id}","check_value":"kc1.x"}}"#),
            ),
            (Action::ShowKit, r#"{"type":"show_kit"}"#.to_string()),
            (Action::StopSync, r#"{"type":"stop_sync"}"#.to_string()),
        ];
        for (action, json) in cases {
            assert_eq!(serde_json::to_string(&action).unwrap(), json);
        }
    }

    #[test]
    fn persisted_names_round_trip() {
        for state in State::ALL {
            assert_eq!(State::parse(state.as_str()).unwrap(), state);
        }
        for reason in [
            PauseReason::AccountUnavailable,
            PauseReason::AccountChanged,
            PauseReason::LibraryMissing,
        ] {
            assert_eq!(PauseReason::parse(reason.as_str()).unwrap(), reason);
        }
        for env in [Environment::Development, Environment::Production] {
            assert_eq!(Environment::parse(env.as_str()).unwrap(), env);
        }
        assert!(State::parse("bogus").is_err());
    }

    #[test]
    fn every_state_has_reason_and_user_actions() {
        for state in State::ALL {
            let mut enrollment = in_state(state);
            for reason in [
                None,
                Some(PauseReason::AccountUnavailable),
                Some(PauseReason::AccountChanged),
                Some(PauseReason::LibraryMissing),
            ] {
                enrollment.pause_reason = reason;
                let (_, user_actions) = describe(&enrollment);
                assert!(!user_actions.is_empty(), "{state:?} {reason:?}");
            }
        }
    }

    #[test]
    fn unhandled_events_leave_the_state_unchanged() {
        let current = in_state(State::Off);
        let outcome = transition(&current, &Event::KitConfirmed, &ctx(), None);
        assert_eq!(outcome.next, current);
        assert!(outcome.actions.is_empty());
        assert_eq!(outcome.key, KeyChange::Unchanged);
    }

    // -- US1: creating the library (#273) --------------------------------------------------

    pub(crate) fn account(id: &str) -> Event {
        Event::Account {
            status: AccountStatus::Available,
            account_id: Some(id.into()),
            environment: Some(Environment::Production),
        }
    }

    pub(crate) fn remote_none() -> Event {
        Event::Remote {
            result: RemoteResult::None,
            library_id: None,
            check_value: None,
        }
    }

    fn remote_failed() -> Event {
        Event::Remote {
            result: RemoteResult::Failed,
            library_id: None,
            check_value: None,
        }
    }

    fn key_stored(ok: bool) -> Event {
        Event::KeyStored {
            result: if ok {
                StepResult::Ok
            } else {
                StepResult::Failed
            },
        }
    }

    fn created(result: CreatedResult) -> Event {
        Event::Created {
            result,
            library_id: None,
            check_value: None,
        }
    }

    fn keychain(result: KeychainResult) -> Event {
        Event::Keychain { result }
    }

    /// Off → checking → (account) → creating, with the key generated and attached.
    pub(crate) fn creating() -> (Enrollment, SyncKey) {
        let mut e = transition(&Enrollment::default(), &Event::TurnOn, &ctx(), None).next;
        e = transition(&e, &account("_alice"), &ctx(), None).next;
        let mut outcome = transition(&e, &remote_none(), &ctx(), None);
        assert_eq!(outcome.key, KeyChange::GenerateNew);
        let key = SyncKey::generate().unwrap();
        outcome.attach_new_key(&key).unwrap();
        (outcome.next, key)
    }

    fn all_events() -> Vec<Event> {
        vec![
            account("_alice"),
            remote_none(),
            remote_failed(),
            keychain(KeychainResult::Found),
            keychain(KeychainResult::NotFound),
            key_stored(true),
            created(CreatedResult::Created),
            Event::KitEntered,
            Event::KitConfirmed,
            Event::StartNewLibrary,
            Event::TurnOff,
            Event::Refresh,
        ]
    }

    #[test]
    fn nothing_before_turn_on() {
        let off = Enrollment::default();
        let key = SyncKey::generate().unwrap();
        for event in all_events() {
            let outcome = transition(&off, &event, &ctx(), Some(&key));
            assert_eq!(outcome.next, off, "{event:?}");
            assert!(outcome.actions.is_empty(), "{event:?}");
            assert_eq!(outcome.key, KeyChange::Unchanged, "{event:?}");
        }
    }

    #[test]
    fn turning_on_checks_the_account_then_looks_at_the_remote() {
        let checking = transition(&Enrollment::default(), &Event::TurnOn, &ctx(), None);
        assert_eq!(checking.next.state, State::Checking);
        assert_eq!(checking.actions, vec![Action::CheckAccount]);
        let looked = transition(&checking.next, &account("_alice"), &ctx(), None);
        assert_eq!(looked.next.account_id.as_deref(), Some("_alice"));
        assert_eq!(looked.next.environment, Some(Environment::Production));
        assert_eq!(looked.actions, vec![Action::LookRemote]);
    }

    #[test]
    fn failed_look_never_creates() {
        let checking = transition(&Enrollment::default(), &Event::TurnOn, &ctx(), None).next;
        let checking = transition(&checking, &account("_alice"), &ctx(), None).next;
        let outcome = transition(&checking, &remote_failed(), &ctx(), None);
        assert_eq!(outcome.next.state, State::Checking);
        assert!(outcome.actions.is_empty());
        assert_eq!(outcome.reason, Reason::IcloudUnreachable);
        assert_eq!(outcome.key, KeyChange::Unchanged);
        // Without a completed account look, "none" doesn't create either.
        let no_account = transition(&Enrollment::default(), &Event::TurnOn, &ctx(), None).next;
        assert_eq!(
            transition(&no_account, &remote_none(), &ctx(), None)
                .next
                .state,
            State::Checking
        );
    }

    #[test]
    fn an_unavailable_account_keeps_checking() {
        let checking = transition(&Enrollment::default(), &Event::TurnOn, &ctx(), None).next;
        let outcome = transition(
            &checking,
            &Event::Account {
                status: AccountStatus::NoAccount,
                account_id: None,
                environment: None,
            },
            &ctx(),
            None,
        );
        assert_eq!(outcome.next.state, State::Checking);
        assert_eq!(outcome.reason, Reason::AccountUnavailable);
        assert!(outcome.actions.is_empty());
    }

    #[test]
    fn create_generates_key_identity_and_check_value() {
        let (e, key) = creating();
        assert_eq!(e.state, State::Creating);
        assert_eq!(e.library_id, Some(ctx().fresh_library_id));
        assert_eq!(e.attempt_id, Some(ctx().fresh_attempt_id));
        let check = e.check_value.clone().unwrap();
        assert_eq!(
            crate::crypto::verify_sync_key_check(&key, &e.library_id.unwrap(), &check),
            crate::crypto::KeyCheck::Verified
        );
    }

    #[test]
    fn the_key_is_stored_before_the_library_is_published() {
        let checking = transition(&Enrollment::default(), &Event::TurnOn, &ctx(), None).next;
        let checking = transition(&checking, &account("_alice"), &ctx(), None).next;
        let first = transition(&checking, &remote_none(), &ctx(), None);
        assert_eq!(
            first.actions,
            vec![Action::StoreKey {
                library_id: ctx().fresh_library_id
            }]
        );
        let (e, _) = creating();
        let stored = transition(&e, &key_stored(true), &ctx(), None);
        assert_eq!(
            stored.actions,
            vec![Action::CreateRemote {
                library_id: e.library_id.unwrap(),
                check_value: e.check_value.clone().unwrap(),
            }]
        );
    }

    #[test]
    fn created_shows_the_kit_and_confirming_starts_sync() {
        let (e, _) = creating();
        let shown = transition(&e, &created(CreatedResult::Created), &ctx(), None);
        assert_eq!(shown.next.state, State::AwaitingKitConfirmation);
        assert_eq!(shown.actions, vec![Action::ShowKit]);
        let confirmed = transition(&shown.next, &Event::KitConfirmed, &ctx(), None);
        assert_eq!(confirmed.next.state, State::Enrolled);
        assert_eq!(confirmed.next.kit_confirmed_at, Some(ctx().now));
        assert_eq!(confirmed.next.attempt_id, None);
        assert_eq!(confirmed.actions, vec![Action::StartSync]);
    }

    #[test]
    fn a_relaunch_before_confirming_reads_the_key_then_shows_the_kit_again() {
        let (e, key) = creating();
        let awaiting = transition(&e, &created(CreatedResult::Created), &ctx(), None).next;
        let refreshed = transition(&awaiting, &Event::Refresh, &ctx(), None);
        assert_eq!(
            refreshed.actions,
            vec![Action::LookupKey {
                library_id: awaiting.library_id.unwrap()
            }]
        );
        let found = transition(
            &awaiting,
            &keychain(KeychainResult::Found),
            &ctx(),
            Some(&key),
        );
        assert_eq!(found.key, KeyChange::Adopt);
        assert_eq!(found.actions, vec![Action::ShowKit]);
        let missing = transition(&awaiting, &keychain(KeychainResult::NotFound), &ctx(), None);
        assert_eq!(missing.reason, Reason::KeychainFailed);
        assert!(missing.actions.is_empty());
    }

    #[test]
    fn failed_steps_stay_creating_with_a_reason() {
        let (e, _) = creating();
        let store = transition(&e, &key_stored(false), &ctx(), None);
        assert_eq!(store.next, e);
        assert_eq!(store.reason, Reason::KeychainFailed);
        let create = transition(&e, &created(CreatedResult::Failed), &ctx(), None);
        assert_eq!(create.next, e);
        assert_eq!(create.reason, Reason::IcloudUnreachable);
    }

    #[test]
    fn an_interrupted_creation_resumes_the_same_attempt() {
        let (e, key) = creating();
        let library = e.library_id.unwrap();
        // Relaunch: get the key back first.
        let refreshed = transition(&e, &Event::Refresh, &ctx(), None);
        assert_eq!(
            refreshed.actions,
            vec![Action::LookupKey {
                library_id: library
            }]
        );
        // Stored before the quit: adopt it, then look.
        let found = transition(&e, &keychain(KeychainResult::Found), &ctx(), Some(&key));
        assert_eq!(found.key, KeyChange::Adopt);
        assert_eq!(found.actions, vec![Action::LookRemote]);
        // Never stored: a new key for the same library.
        let missing = transition(&e, &keychain(KeychainResult::NotFound), &ctx(), None);
        assert_eq!(missing.key, KeyChange::GenerateNew);
        assert_eq!(missing.next.library_id, Some(library));
        assert_eq!(missing.next.attempt_id, e.attempt_id);
        assert_eq!(
            missing.actions,
            vec![Action::StoreKey {
                library_id: library
            }]
        );
        // Not published yet: publish; published: on to the kit.
        let none = transition(&e, &remote_none(), &ctx(), None);
        assert!(matches!(none.actions[..], [Action::CreateRemote { .. }]));
        let own = transition(
            &e,
            &Event::Remote {
                result: RemoteResult::Library,
                library_id: Some(library),
                check_value: e.check_value.clone(),
            },
            &ctx(),
            None,
        );
        assert_eq!(own.next.state, State::AwaitingKitConfirmation);
        assert_eq!(own.actions, vec![Action::ShowKit]);
    }

    // -- US2: joining the account's library (#273) -----------------------------------------

    fn remote_library(library: Uuid, check_value: &str) -> Event {
        Event::Remote {
            result: RemoteResult::Library,
            library_id: Some(library),
            check_value: Some(check_value.into()),
        }
    }

    /// Off → checking → (account): ready to look at the remote.
    fn looked_at_account() -> Enrollment {
        let e = transition(&Enrollment::default(), &Event::TurnOn, &ctx(), None).next;
        transition(&e, &account("_alice"), &ctx(), None).next
    }

    /// The account's library made elsewhere: its id, key, and check value.
    fn other_library() -> (Uuid, SyncKey, String) {
        let library = Uuid::from_bytes([9; 16]);
        let key = SyncKey::generate().unwrap();
        let check = crate::crypto::make_sync_key_check(&key, &library).unwrap();
        (library, key, check)
    }

    #[test]
    fn an_empty_library_waits_for_the_key_of_the_accounts_library() {
        let (library, _, check) = other_library();
        let outcome = transition(
            &looked_at_account(),
            &remote_library(library, &check),
            &ctx(),
            None,
        );
        assert_eq!(outcome.next.state, State::AwaitingKey);
        assert_eq!(outcome.next.library_id, Some(library));
        assert_eq!(outcome.next.check_value.as_deref(), Some(check.as_str()));
        assert_eq!(
            outcome.actions,
            vec![Action::LookupKey {
                library_id: library
            }]
        );
    }

    #[test]
    fn a_verified_key_from_the_keychain_enrolls() {
        let (library, key, check) = other_library();
        let waiting = transition(
            &looked_at_account(),
            &remote_library(library, &check),
            &ctx(),
            None,
        )
        .next;
        let found = transition(
            &waiting,
            &keychain(KeychainResult::Found),
            &ctx(),
            Some(&key),
        );
        assert_eq!(found.next.state, State::Enrolled);
        assert_eq!(found.key, KeyChange::Adopt);
        assert_eq!(found.actions, vec![Action::StartSync]);
    }

    #[test]
    fn a_key_that_does_not_verify_is_not_adopted() {
        let (library, _, check) = other_library();
        let waiting = transition(
            &looked_at_account(),
            &remote_library(library, &check),
            &ctx(),
            None,
        )
        .next;
        let wrong = SyncKey::generate().unwrap();
        let outcome = transition(
            &waiting,
            &keychain(KeychainResult::Found),
            &ctx(),
            Some(&wrong),
        );
        assert_eq!(outcome.next, waiting);
        assert_eq!(outcome.key, KeyChange::Unchanged);
        assert_eq!(outcome.reason, Reason::KeyBelongsToOtherLibrary);
        assert!(outcome.actions.is_empty());
    }

    #[test]
    fn without_the_key_the_reader_can_enter_the_kit_or_turn_off() {
        let (library, _, check) = other_library();
        let waiting = transition(
            &looked_at_account(),
            &remote_library(library, &check),
            &ctx(),
            None,
        )
        .next;
        let missing = transition(&waiting, &keychain(KeychainResult::NotFound), &ctx(), None);
        assert_eq!(missing.next.state, State::AwaitingKey);
        assert!(missing.actions.is_empty());
        assert_eq!(
            missing.user_actions,
            vec![UserAction::EnterKit, UserAction::TurnOff]
        );
        // Looking again: the account, then the remote, then the Keychain.
        let refreshed = transition(&waiting, &Event::Refresh, &ctx(), None);
        assert_eq!(refreshed.actions, vec![Action::CheckAccount]);
        let same = transition(&waiting, &account("_alice"), &ctx(), None);
        assert_eq!(same.actions, vec![Action::LookRemote]);
        let still = transition(&waiting, &remote_library(library, &check), &ctx(), None);
        assert_eq!(still.next.state, State::AwaitingKey);
        assert_eq!(
            still.actions,
            vec![Action::LookupKey {
                library_id: library
            }]
        );
    }

    #[test]
    fn losing_the_race_discards_the_own_key_and_joins_the_winner() {
        let (e, _) = creating();
        let own = e.library_id.unwrap();
        let (library, _, check) = other_library();
        let lost = transition(
            &e,
            &Event::Created {
                result: CreatedResult::Exists,
                library_id: Some(library),
                check_value: Some(check.clone()),
            },
            &ctx(),
            None,
        );
        assert_eq!(lost.next.state, State::AwaitingKey);
        assert_eq!(lost.next.library_id, Some(library));
        assert_eq!(lost.next.attempt_id, None);
        assert_eq!(lost.key, KeyChange::Discard);
        assert_eq!(
            lost.actions,
            vec![
                Action::DeleteKey { library_id: own },
                Action::LookupKey {
                    library_id: library
                }
            ]
        );
        // The same when an interrupted attempt finds another library on resuming.
        let resumed = transition(&e, &remote_library(library, &check), &ctx(), None);
        assert_eq!(resumed.next.state, State::AwaitingKey);
        assert_eq!(resumed.key, KeyChange::Discard);
    }

    #[test]
    fn populated_join_refused() {
        let (library, _, check) = other_library();
        let books = Context {
            library_has_books: true,
            ..ctx()
        };
        let outcome = transition(
            &looked_at_account(),
            &remote_library(library, &check),
            &books,
            None,
        );
        assert_eq!(outcome.next.state, State::JoinRefused);
        assert!(outcome.actions.is_empty());
        assert_eq!(outcome.reason, Reason::LibraryHasBooks);
        // Losing a race with books: refused too, and the own key is still discarded.
        let (e, _) = creating();
        let lost = transition(
            &e,
            &Event::Created {
                result: CreatedResult::Exists,
                library_id: Some(library),
                check_value: Some(check),
            },
            &books,
            None,
        );
        assert_eq!(lost.next.state, State::JoinRefused);
        assert_eq!(lost.key, KeyChange::Discard);
        assert_eq!(
            lost.actions,
            vec![Action::DeleteKey {
                library_id: e.library_id.unwrap()
            }]
        );
    }

    /// The device waits for `library`'s key (joined an account whose library has `check`).
    fn waiting_for(library: Uuid, check: &str) -> Enrollment {
        transition(
            &looked_at_account(),
            &remote_library(library, check),
            &ctx(),
            None,
        )
        .next
    }

    #[test]
    fn a_verified_kit_stores_the_key_and_enrolls() {
        let (library, key, check) = other_library();
        let entered = transition(
            &waiting_for(library, &check),
            &Event::KitEntered,
            &ctx(),
            Some(&key),
        );
        assert_eq!(entered.next.state, State::Enrolled);
        assert_eq!(entered.key, KeyChange::Adopt);
        assert_eq!(
            entered.actions,
            vec![
                Action::StoreKey {
                    library_id: library
                },
                Action::StartSync
            ]
        );
    }

    #[test]
    fn unverified_key_is_rejected() {
        let (library, _, check) = other_library();
        let waiting = waiting_for(library, &check);
        let wrong = SyncKey::generate().unwrap();
        let entered = transition(&waiting, &Event::KitEntered, &ctx(), Some(&wrong));
        assert_eq!(entered.next, waiting);
        assert_eq!(entered.reason, Reason::KitWrongLibrary);
        assert!(entered.actions.is_empty());
        assert_eq!(entered.key, KeyChange::Unchanged);
    }

    #[test]
    fn kit_for_other_library_rejected() {
        let (library, _, check) = other_library();
        let waiting = waiting_for(library, &check);
        let elsewhere = Uuid::from_bytes([7; 16]);
        let other_key = SyncKey::generate().unwrap();
        // A real kit, but for a library this account doesn't hold.
        let _ = crate::crypto::make_sync_key_check(&other_key, &elsewhere).unwrap();
        let entered = transition(&waiting, &Event::KitEntered, &ctx(), Some(&other_key));
        assert_eq!(entered.next.state, State::AwaitingKey);
        assert_eq!(entered.reason, Reason::KitWrongLibrary);
        assert!(entered.actions.is_empty());
    }

    #[test]
    fn a_newer_check_value_asks_for_an_update() {
        let (library, key, _) = other_library();
        let waiting = waiting_for(library, "kc2.AAAA");
        let entered = transition(&waiting, &Event::KitEntered, &ctx(), Some(&key));
        assert_eq!(entered.next, waiting);
        assert_eq!(entered.reason, Reason::KitNewerVersion);
        assert!(entered.actions.is_empty());
    }

    #[test]
    fn a_kit_without_a_key_changes_nothing() {
        let (library, _, check) = other_library();
        let waiting = waiting_for(library, &check);
        let entered = transition(&waiting, &Event::KitEntered, &ctx(), None);
        assert_eq!(entered.next, waiting);
        assert!(entered.actions.is_empty());
    }

    /// Enrolled in the account's library `[9; 16]` as `_alice`, in production.
    fn enrolled() -> (Enrollment, SyncKey) {
        let (library, key, check) = other_library();
        let e = Enrollment {
            state: State::Enrolled,
            library_id: Some(library),
            account_id: Some("_alice".into()),
            environment: Some(Environment::Production),
            check_value: Some(check),
            ..Enrollment::default()
        };
        (e, key)
    }

    fn unavailable(status: AccountStatus) -> Event {
        Event::Account {
            status,
            account_id: None,
            environment: None,
        }
    }

    #[test]
    fn an_unavailable_account_pauses_and_stops_sync() {
        let (e, _) = enrolled();
        for status in [
            AccountStatus::NoAccount,
            AccountStatus::Restricted,
            AccountStatus::TemporarilyUnavailable,
        ] {
            let paused = transition(&e, &unavailable(status), &ctx(), None);
            assert_eq!(paused.next.state, State::Paused);
            assert_eq!(
                paused.next.pause_reason,
                Some(PauseReason::AccountUnavailable)
            );
            assert_eq!(paused.reason, Reason::AccountUnavailable);
            assert_eq!(paused.actions, vec![Action::StopSync]);
            // The binding stays, so the same account resumes it.
            assert_eq!(paused.next.library_id, e.library_id);
            assert_eq!(paused.next.account_id, e.account_id);
        }
    }

    #[test]
    fn another_account_pauses_and_records_it() {
        let (e, _) = enrolled();
        let paused = transition(&e, &account("_bob"), &ctx(), None);
        assert_eq!(paused.next.state, State::Paused);
        assert_eq!(paused.next.pause_reason, Some(PauseReason::AccountChanged));
        assert_eq!(paused.next.observed_account_id.as_deref(), Some("_bob"));
        assert_eq!(paused.next.account_id.as_deref(), Some("_alice"));
        assert_eq!(paused.actions, vec![Action::StopSync]);
        assert_eq!(
            paused.user_actions,
            vec![UserAction::StartNewLibrary, UserAction::TurnOff]
        );
        // Nothing is looked at or sent in Bob's account.
        assert!(!paused.actions.contains(&Action::LookRemote));
    }

    #[test]
    fn another_environment_pauses() {
        let (e, _) = enrolled();
        let development = Event::Account {
            status: AccountStatus::Available,
            account_id: Some("_alice".into()),
            environment: Some(Environment::Development),
        };
        let paused = transition(&e, &development, &ctx(), None);
        assert_eq!(paused.next.state, State::Paused);
        assert_eq!(paused.next.pause_reason, Some(PauseReason::AccountChanged));
        assert_eq!(paused.actions, vec![Action::StopSync]);
    }

    #[test]
    fn the_bound_account_again_resumes_through_the_keychain() {
        let (e, key) = enrolled();
        let library = e.library_id.unwrap();
        let check = e.check_value.clone().unwrap();
        let paused = transition(&e, &account("_bob"), &ctx(), None).next;
        let back = transition(&paused, &account("_alice"), &ctx(), None);
        assert_eq!(back.next.state, State::Paused);
        assert_eq!(back.actions, vec![Action::LookRemote]);
        // Still there: wait for the key, even though this library holds books (rejoin).
        let books = Context {
            library_has_books: true,
            ..ctx()
        };
        let rejoin = transition(&paused, &remote_library(library, &check), &books, None);
        assert_eq!(rejoin.next.state, State::AwaitingKey);
        assert_eq!(
            rejoin.actions,
            vec![Action::LookupKey {
                library_id: library
            }]
        );
        let resumed = transition(
            &rejoin.next,
            &keychain(KeychainResult::Found),
            &ctx(),
            Some(&key),
        );
        assert_eq!(resumed.next.state, State::Enrolled);
        assert_eq!(resumed.actions, vec![Action::StartSync]);
    }

    #[test]
    fn a_missing_library_pauses_and_the_reader_may_start_a_new_one() {
        let (e, _) = enrolled();
        let refreshed = transition(&e, &Event::Refresh, &ctx(), None);
        assert_eq!(refreshed.actions, vec![Action::CheckAccount]);
        let missing = transition(&e, &remote_none(), &ctx(), None);
        assert_eq!(missing.next.state, State::Paused);
        assert_eq!(missing.next.pause_reason, Some(PauseReason::LibraryMissing));
        assert_eq!(missing.reason, Reason::LibraryMissing);
        assert_eq!(missing.actions, vec![Action::StopSync]);
        // A failed look isn't "missing".
        assert_eq!(transition(&e, &remote_failed(), &ctx(), None).next, e);

        let new = transition(&missing.next, &Event::StartNewLibrary, &ctx(), None);
        assert_eq!(new.next.state, State::Checking);
        assert_eq!(new.next.library_id, None);
        assert_eq!(new.key, KeyChange::Discard);
        assert_eq!(new.actions, vec![Action::CheckAccount]);
        // The usual creation path follows: a completed look that finds nothing (invariant 1).
        let looked = transition(&new.next, &account("_alice"), &ctx(), None).next;
        let creating = transition(&looked, &remote_none(), &ctx(), None);
        assert_eq!(creating.next.state, State::Creating);
        assert_eq!(creating.next.library_id, Some(ctx().fresh_library_id));
        assert_eq!(creating.key, KeyChange::GenerateNew);
    }

    #[test]
    fn start_new_library_in_another_account() {
        let (e, _) = enrolled();
        let paused = transition(&e, &account("_bob"), &ctx(), None).next;
        let new = transition(&paused, &Event::StartNewLibrary, &ctx(), None);
        assert_eq!(new.next.state, State::Checking);
        let looked = transition(&new.next, &account("_bob"), &ctx(), None).next;
        assert_eq!(looked.account_id.as_deref(), Some("_bob"));
        let creating = transition(&looked, &remote_none(), &ctx(), None);
        assert_eq!(creating.next.state, State::Creating);
        assert_ne!(creating.next.library_id, e.library_id);
        assert_eq!(creating.key, KeyChange::GenerateNew);
        // Not offered while the account is merely unavailable.
        let away = transition(&e, &unavailable(AccountStatus::NoAccount), &ctx(), None).next;
        assert_eq!(
            transition(&away, &Event::StartNewLibrary, &ctx(), None).next,
            away
        );
    }

    #[test]
    fn turn_off_keeps_the_binding_and_the_key() {
        let (e, _) = enrolled();
        let bound = [
            State::Checking,
            State::Creating,
            State::AwaitingKitConfirmation,
            State::Enrolled,
            State::AwaitingKey,
            State::JoinRefused,
            State::Paused,
        ];
        for state in bound {
            let from = Enrollment { state, ..e.clone() };
            let off = transition(&from, &Event::TurnOff, &ctx(), None);
            assert_eq!(off.next.state, State::Off, "{state:?}");
            assert_eq!(off.actions, vec![Action::StopSync], "{state:?}");
            assert_eq!(off.next.library_id, e.library_id, "{state:?}");
            assert_eq!(off.next.check_value, e.check_value, "{state:?}");
        }
        assert!(
            transition(&in_state(State::Off), &Event::TurnOff, &ctx(), None)
                .actions
                .is_empty()
        );
    }

    #[test]
    fn turning_on_again_rejoins_the_last_library_even_with_books() {
        let (e, _) = enrolled();
        let library = e.library_id.unwrap();
        let check = e.check_value.clone().unwrap();
        let off = transition(&e, &Event::TurnOff, &ctx(), None).next;
        let on = transition(&off, &Event::TurnOn, &ctx(), None).next;
        let looked = transition(&on, &account("_alice"), &ctx(), None).next;
        let books = Context {
            library_has_books: true,
            ..ctx()
        };
        let rejoin = transition(&looked, &remote_library(library, &check), &books, None);
        assert_eq!(rejoin.next.state, State::AwaitingKey);
        assert_eq!(
            rejoin.actions,
            vec![Action::LookupKey {
                library_id: library
            }]
        );
        // Any other library is refused while this one holds books.
        let other = Uuid::from_bytes([3; 16]);
        let refused = transition(&looked, &remote_library(other, &check), &books, None);
        assert_eq!(refused.next.state, State::JoinRefused);
        assert!(refused.actions.is_empty());
    }
}
