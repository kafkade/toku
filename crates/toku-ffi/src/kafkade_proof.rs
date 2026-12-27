//! A throwaway proof for kafkade-core spec 002: KafkadeKit's planned value types cross toku's
//! C interface and back unchanged. Lives only on the branch `proof/kafkadekit-types` and is
//! never merged. All data is made up.
//!
//! Follows toku's rules: every call returns a [`TokuStatus`]; inputs are caller-owned and
//! copied; outputs go into caller buffers, and a buffer that is too small gets the size it
//! needs and nothing else; Rust never returns memory the caller must free. A typed failure
//! returns [`TokuStatus::ErrorProofFailure`], and [`toku_proof_last_failure`] reports it.

use std::cell::RefCell;
use std::panic::AssertUnwindSafe;

use crate::{TokuStatus, clear_last_error, ffi_guard, set_last_error};

const MAX_ID_BYTES: usize = 255;
const MAX_TOKEN_BYTES: usize = 1024;
const MAX_PAYLOAD_BYTES: usize = 1 << 20;

/// The kind of a typed failure. `None` means "no failure" where one is optional.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokuProofKind {
    None = 0,
    NotFound = 1,
    Conflict = 2,
    RefusedTooLarge = 3,
    RefusedWrongKind = 4,
    RefusedNotAllowed = 5,
    Unavailable = 6,
}

/// A record going in: caller-owned bytes, copied by Rust. A null pointer with length 0 is
/// empty.
#[repr(C)]
pub struct TokuProofRecordIn {
    pub id: *const u8,
    pub id_len: usize,
    pub payload: *const u8,
    pub payload_len: usize,
    pub token: *const u8,
    pub token_len: usize,
    pub has_token: bool,
}

/// A record coming out, into caller buffers. The `_len` fields are always set to the sizes
/// needed; the bytes are written only if every buffer is large enough.
#[repr(C)]
pub struct TokuProofRecordOut {
    pub id: *mut u8,
    pub id_capacity: usize,
    pub id_len: usize,
    pub payload: *mut u8,
    pub payload_capacity: usize,
    pub payload_len: usize,
    pub token: *mut u8,
    pub token_capacity: usize,
    pub token_len: usize,
    pub has_token: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Record {
    id: Vec<u8>,
    payload: Vec<u8>,
    token: Option<Vec<u8>>,
}

/// A typed failure: its kind, and the identifier or change token that goes with it.
#[derive(Clone, PartialEq, Eq)]
struct Failure {
    kind: TokuProofKind,
    detail: Vec<u8>,
}

impl Failure {
    fn refused(kind: TokuProofKind) -> Self {
        Self {
            kind,
            detail: Vec::new(),
        }
    }
}

thread_local! {
    static LAST_FAILURE: RefCell<Option<Failure>> = const { RefCell::new(None) };
}

/// Records a typed failure for [`toku_proof_last_failure`]. The message names the kind and
/// sizes, never the bytes.
fn fail(failure: Failure) -> TokuStatus {
    set_last_error(&format!(
        "proof failure {:?} with {} bytes of detail",
        failure.kind,
        failure.detail.len()
    ));
    LAST_FAILURE.with(|cell| *cell.borrow_mut() = Some(failure));
    TokuStatus::ErrorProofFailure
}

fn reset() {
    clear_last_error();
    LAST_FAILURE.with(|cell| *cell.borrow_mut() = None);
}

/// Copies caller bytes. A null pointer is allowed only with length 0.
///
/// # Safety
/// `ptr` must point to `len` readable bytes, or be null with `len` 0.
unsafe fn read(ptr: *const u8, len: usize) -> Result<Vec<u8>, TokuStatus> {
    if len == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() {
        set_last_error("null pointer with a non-zero length");
        return Err(TokuStatus::ErrorNullPointer);
    }
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec())
}

/// # Safety
/// `input` must be null or point to a valid record whose pointers follow [`read`].
unsafe fn read_record(input: *const TokuProofRecordIn) -> Result<Record, TokuStatus> {
    if input.is_null() {
        set_last_error("null record");
        return Err(TokuStatus::ErrorNullPointer);
    }
    let input = unsafe { &*input };
    Ok(Record {
        id: unsafe { read(input.id, input.id_len) }?,
        payload: unsafe { read(input.payload, input.payload_len) }?,
        token: if input.has_token {
            Some(unsafe { read(input.token, input.token_len) }?)
        } else {
            None
        },
    })
}

fn check(record: &Record) -> Result<(), Failure> {
    if record.id.len() > MAX_ID_BYTES
        || record.payload.len() > MAX_PAYLOAD_BYTES
        || record
            .token
            .as_ref()
            .is_some_and(|t| t.len() > MAX_TOKEN_BYTES)
    {
        return Err(Failure::refused(TokuProofKind::RefusedTooLarge));
    }
    if record.id.is_empty() || std::str::from_utf8(&record.id).is_err() {
        return Err(Failure::refused(TokuProofKind::RefusedWrongKind));
    }
    Ok(())
}

/// Copies `bytes` into a caller buffer of `capacity`, if it fits. Returns whether it fit.
///
/// # Safety
/// `out` must point to `capacity` writable bytes, or be null with `capacity` 0.
unsafe fn write(bytes: &[u8], out: *mut u8, capacity: usize) -> bool {
    if bytes.len() > capacity || (!bytes.is_empty() && out.is_null()) {
        return false;
    }
    if !bytes.is_empty() {
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len()) };
    }
    true
}

/// # Safety
/// `output` must be null or point to a valid record whose buffers follow [`write`].
unsafe fn write_record(record: &Record, output: *mut TokuProofRecordOut) -> TokuStatus {
    if output.is_null() {
        set_last_error("null output record");
        return TokuStatus::ErrorNullPointer;
    }
    let output = unsafe { &mut *output };
    let token = record.token.as_deref().unwrap_or_default();
    output.id_len = record.id.len();
    output.payload_len = record.payload.len();
    output.token_len = token.len();
    output.has_token = record.token.is_some();
    let fits = record.id.len() <= output.id_capacity
        && record.payload.len() <= output.payload_capacity
        && token.len() <= output.token_capacity;
    if !fits {
        set_last_error("an output buffer is too small; the sizes needed are set");
        return TokuStatus::ErrorInvalidArgument;
    }
    let written = unsafe {
        write(&record.id, output.id, output.id_capacity)
            && write(&record.payload, output.payload, output.payload_capacity)
            && write(token, output.token, output.token_capacity)
    };
    if !written {
        set_last_error("null output buffer");
        return TokuStatus::ErrorNullPointer;
    }
    TokuStatus::Ok
}

/// # Safety
/// `detail` must follow [`read`].
unsafe fn read_failure(
    kind: TokuProofKind,
    detail: *const u8,
    len: usize,
) -> Result<Failure, TokuStatus> {
    Ok(Failure {
        kind,
        detail: unsafe { read(detail, len) }?,
    })
}

/// Returns the record unchanged, into `output`.
///
/// # Safety
/// `input` and `output` must be valid records whose pointers point to the stated lengths and
/// capacities.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_proof_echo_record(
    input: *const TokuProofRecordIn,
    output: *mut TokuProofRecordOut,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        reset();
        let record = match unsafe { read_record(input) } {
            Ok(record) => record,
            Err(status) => return status,
        };
        if let Err(failure) = check(&record) {
            return fail(failure);
        }
        unsafe { write_record(&record, output) }
    }))
}

/// Takes a failure and returns it as a typed failure, so failures cross both ways.
///
/// # Safety
/// `detail` must point to `detail_len` readable bytes, or be null with length 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_proof_echo_failure(
    kind: TokuProofKind,
    detail: *const u8,
    detail_len: usize,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        reset();
        match unsafe { read_failure(kind, detail, detail_len) } {
            Ok(failure) => fail(failure),
            Err(status) => status,
        }
    }))
}

/// Returns a new change token in `out`, or the failure the caller asks for. `fail_kind`
/// `None` means succeed. `out_len` is always set to the size needed.
///
/// # Safety
/// `input` must be a valid record; `fail_detail` must follow the input rules; `out` must
/// point to `out_capacity` writable bytes; `out_len` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_proof_save(
    input: *const TokuProofRecordIn,
    fail_kind: TokuProofKind,
    fail_detail: *const u8,
    fail_detail_len: usize,
    out: *mut u8,
    out_capacity: usize,
    out_len: *mut usize,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        reset();
        if out_len.is_null() {
            set_last_error("null out_len pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let record = match unsafe { read_record(input) } {
            Ok(record) => record,
            Err(status) => return status,
        };
        if let Err(failure) = check(&record) {
            return fail(failure);
        }
        if fail_kind != TokuProofKind::None {
            return match unsafe { read_failure(fail_kind, fail_detail, fail_detail_len) } {
                Ok(failure) => fail(failure),
                Err(status) => status,
            };
        }
        let current = record
            .token
            .as_deref()
            .and_then(|t| t.get(..8))
            .and_then(|t| <[u8; 8]>::try_from(t).ok())
            .map_or(0, u64::from_le_bytes);
        let next = (current + 1).to_le_bytes();
        unsafe { *out_len = next.len() };
        if unsafe { write(&next, out, out_capacity) } {
            TokuStatus::Ok
        } else {
            set_last_error("the token buffer is too small; out_len is the size needed");
            TokuStatus::ErrorInvalidArgument
        }
    }))
}

/// Writes the payload's length to `out`, to time a crossing in one direction.
///
/// # Safety
/// `payload` must point to `len` readable bytes, or be null with length 0; `out` must be
/// valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_proof_size(
    payload: *const u8,
    len: usize,
    out: *mut u64,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        reset();
        if out.is_null() || (payload.is_null() && len > 0) {
            set_last_error("null pointer");
            return TokuStatus::ErrorNullPointer;
        }
        unsafe { *out = len as u64 };
        TokuStatus::Ok
    }))
}

/// Panics on purpose, to show a panic arrives as `TOKU_STATUS_ERROR_PANIC`.
#[unsafe(no_mangle)]
pub extern "C" fn toku_proof_panic() -> TokuStatus {
    ffi_guard(|| -> TokuStatus { panic!("a deliberate panic for the binding proof") })
}

/// Reports the last typed failure on this thread: its kind in `out_kind`, and its detail in
/// `out_detail`. `out_detail_len` is always set to the size needed; the detail is written only
/// if it fits. With no failure, the kind is `None`.
///
/// # Safety
/// `out_kind` and `out_detail_len` must be valid; `out_detail` must point to
/// `out_detail_capacity` writable bytes, or be null with capacity 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_proof_last_failure(
    out_kind: *mut TokuProofKind,
    out_detail: *mut u8,
    out_detail_capacity: usize,
    out_detail_len: *mut usize,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        if out_kind.is_null() || out_detail_len.is_null() {
            set_last_error("null pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let failure = LAST_FAILURE.with(|cell| cell.borrow().clone());
        let (kind, detail) =
            failure.map_or((TokuProofKind::None, Vec::new()), |f| (f.kind, f.detail));
        unsafe {
            *out_kind = kind;
            *out_detail_len = detail.len();
        }
        if unsafe { write(&detail, out_detail, out_detail_capacity) } {
            TokuStatus::Ok
        } else {
            set_last_error("the detail buffer is too small; out_detail_len is the size needed");
            TokuStatus::ErrorInvalidArgument
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toku_last_error;
    use std::ffi::CStr;

    const MARKER: &[u8] = b"KAFKADE-PROOF-SECRET-MARKER";

    fn last_error() -> String {
        let ptr = unsafe { toku_last_error() };
        if ptr.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }

    fn input(record: &Record) -> TokuProofRecordIn {
        let token = record.token.as_deref().unwrap_or_default();
        TokuProofRecordIn {
            id: record.id.as_ptr(),
            id_len: record.id.len(),
            payload: record.payload.as_ptr(),
            payload_len: record.payload.len(),
            token: token.as_ptr(),
            token_len: token.len(),
            has_token: record.token.is_some(),
        }
    }

    fn code(status: TokuStatus) -> i32 {
        status as i32
    }

    fn echo(record: &Record) -> Result<Record, i32> {
        let mut id = vec![0; MAX_ID_BYTES];
        let mut payload = vec![0; MAX_PAYLOAD_BYTES];
        let mut token = vec![0; MAX_TOKEN_BYTES];
        let mut out = TokuProofRecordOut {
            id: id.as_mut_ptr(),
            id_capacity: id.len(),
            id_len: 0,
            payload: payload.as_mut_ptr(),
            payload_capacity: payload.len(),
            payload_len: 0,
            token: token.as_mut_ptr(),
            token_capacity: token.len(),
            token_len: 0,
            has_token: false,
        };
        let status = code(unsafe { toku_proof_echo_record(&input(record), &mut out) });
        if status != code(TokuStatus::Ok) {
            return Err(status);
        }
        id.truncate(out.id_len);
        payload.truncate(out.payload_len);
        token.truncate(out.token_len);
        Ok(Record {
            id,
            payload,
            token: out.has_token.then_some(token),
        })
    }

    fn last_failure() -> Failure {
        let mut kind = TokuProofKind::None;
        let mut detail = vec![0; MAX_TOKEN_BYTES];
        let mut len = 0;
        let status = unsafe {
            toku_proof_last_failure(&mut kind, detail.as_mut_ptr(), detail.len(), &mut len)
        };
        assert_eq!(code(status), code(TokuStatus::Ok));
        detail.truncate(len);
        Failure { kind, detail }
    }

    fn record(id: &str, payload: Vec<u8>, token: Option<Vec<u8>>) -> Record {
        Record {
            id: id.as_bytes().to_vec(),
            payload,
            token,
        }
    }

    #[test]
    fn records_come_back_unchanged() {
        for id in ["note-1", "Café-ñ", "日本語-記録", "🙂"] {
            for payload in [Vec::new(), vec![7; MAX_PAYLOAD_BYTES]] {
                for token in [None, Some(Vec::new()), Some(vec![1; MAX_TOKEN_BYTES])] {
                    let r = record(id, payload.clone(), token);
                    assert!(echo(&r).ok() == Some(r));
                }
            }
        }
    }

    #[test]
    fn limits_are_refused() {
        for (r, kind) in [
            (
                record(&"a".repeat(256), vec![], None),
                TokuProofKind::RefusedTooLarge,
            ),
            (
                record("n", vec![0; MAX_PAYLOAD_BYTES + 1], None),
                TokuProofKind::RefusedTooLarge,
            ),
            (
                record("n", vec![], Some(vec![0; 1025])),
                TokuProofKind::RefusedTooLarge,
            ),
            (record("", vec![], None), TokuProofKind::RefusedWrongKind),
        ] {
            assert_eq!(echo(&r).err(), Some(code(TokuStatus::ErrorProofFailure)));
            assert!(last_failure().kind == kind);
        }
    }

    #[test]
    fn a_small_buffer_gets_the_size_and_nothing_else() {
        let r = record("note-1", vec![9; 10], None);
        let mut payload = [0u8; 4];
        let mut id = [0u8; 255];
        let mut out = TokuProofRecordOut {
            id: id.as_mut_ptr(),
            id_capacity: id.len(),
            id_len: 0,
            payload: payload.as_mut_ptr(),
            payload_capacity: payload.len(),
            payload_len: 0,
            token: std::ptr::null_mut(),
            token_capacity: 0,
            token_len: 0,
            has_token: false,
        };
        let status = unsafe { toku_proof_echo_record(&input(&r), &mut out) };
        assert_eq!(code(status), code(TokuStatus::ErrorInvalidArgument));
        assert_eq!(out.payload_len, 10);
        assert_eq!(payload, [0; 4]);
        assert_eq!(id[0], 0);
    }

    #[test]
    fn failures_come_back_unchanged() {
        let failures = [
            Failure {
                kind: TokuProofKind::NotFound,
                detail: "日本語-記録".as_bytes().to_vec(),
            },
            Failure {
                kind: TokuProofKind::Conflict,
                detail: vec![1, 2, 3],
            },
            Failure::refused(TokuProofKind::RefusedNotAllowed),
            Failure::refused(TokuProofKind::Unavailable),
        ];
        for failure in failures {
            let status = unsafe {
                toku_proof_echo_failure(failure.kind, failure.detail.as_ptr(), failure.detail.len())
            };
            assert_eq!(code(status), code(TokuStatus::ErrorProofFailure));
            assert!(last_failure() == failure);
            let mut token = [0u8; 8];
            let mut len = 0;
            let status = unsafe {
                toku_proof_save(
                    &input(&record("n", vec![], None)),
                    failure.kind,
                    failure.detail.as_ptr(),
                    failure.detail.len(),
                    token.as_mut_ptr(),
                    token.len(),
                    &mut len,
                )
            };
            assert_eq!(code(status), code(TokuStatus::ErrorProofFailure));
            assert!(last_failure() == failure);
        }
    }

    #[test]
    fn save_returns_the_next_token() {
        let mut token = [0u8; 8];
        let mut len = 0;
        let r = record("n", vec![], Some(1u64.to_le_bytes().to_vec()));
        let status = unsafe {
            toku_proof_save(
                &input(&r),
                TokuProofKind::None,
                std::ptr::null(),
                0,
                token.as_mut_ptr(),
                token.len(),
                &mut len,
            )
        };
        assert_eq!(code(status), code(TokuStatus::Ok));
        assert_eq!((len, token), (8, 2u64.to_le_bytes()));
    }

    #[test]
    fn size_counts_bytes_and_a_panic_is_a_status() {
        let payload = vec![0; MAX_PAYLOAD_BYTES];
        let mut size = 0;
        assert_eq!(
            code(unsafe { toku_proof_size(payload.as_ptr(), payload.len(), &mut size) }),
            code(TokuStatus::Ok)
        );
        assert_eq!(size, MAX_PAYLOAD_BYTES as u64);
        assert_eq!(code(toku_proof_panic()), code(TokuStatus::ErrorPanic));
    }

    #[test]
    fn the_marker_never_appears_in_messages() {
        let marker = String::from_utf8_lossy(MARKER).into_owned();
        unsafe { toku_proof_echo_failure(TokuProofKind::Conflict, MARKER.as_ptr(), MARKER.len()) };
        let message = last_error();
        assert!(message.contains("27 bytes"), "{message}");
        assert!(!message.contains(&marker), "{message}");
        let r = record("n", MARKER.to_vec(), Some(vec![0; 2000]));
        assert!(echo(&r).is_err());
        assert!(!last_error().contains(&marker));
    }
}
