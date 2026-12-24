# Contract: recovery kit format v1

## Code

```text
TKS1-AAAAA-BBBBB-CCCCC-DDDDD-EEEEE-FFFFF-GGGGG-HHHHH-IIIII-JJJJJ-KKXX
└─┬┘ └──────────────── 52 base32 key characters ───────────────────┘└┬┘
version                                                         2 check characters
```

- Alphabet: RFC 4648 base32, `A–Z` and `2–7`, no padding. 52 characters carry 260 bits; the
  key is 256 bits and the last 4 bits must be zero (a non-zero tail is a typo).
- Grouping: `TKS1`, ten groups of five, then the last two key characters with the two check
  characters (a group of four). Grouping is cosmetic.
- Check characters (`c1`, `c2`), over GF(32) with `x⁵ + x² + 1`, symbols `s₀…s₅₁` of the key:
  `c1 = s₀ ⊕ s₁ ⊕ … ⊕ s₅₁`, `c2 = ⊕ αⁱ·sᵢ` (α = 2). Detects every single-character error and
  every swap of two adjacent unequal characters, including the check characters.
- Input: case-insensitive; spaces, dashes, and line breaks ignored; `0` read as `O`, `1` as `I`,
  `8` as `B`.

## Errors (in this order)

1. Doesn't start with `TKS` after normalizing → "not a toku recovery kit".
2. Version digit ≠ `1` → "made by a newer toku; update the app".
3. Wrong length or a character outside the alphabet → "typo in group N".
4. Checksum mismatch → "typo"; with the group named when a single substitution in one group
   explains it.
5. Decodes, but the check value doesn't verify for the library → "belongs to another toku
   library" (reported by the state machine, not the decoder).

## Document

Plain text and HTML, rendered by the core (`toku_recovery_kit_render`):

- Title "toku recovery kit", the code, the library's short id (first 8 base32 characters of the
  library UUID), creation date.
- What it's for (setting up sync on a new device when iCloud Keychain doesn't have the key), that
  toku has no copy and no server, and that anyone with the code and access to the iCloud data can
  read the library; keep it offline.
- No account email, server URL, Apple ID, or library title.

## Test vectors

The implementation adds fixed vectors (key bytes → code) to
`crates/toku-core/src/crypto/recovery_kit.rs` tests; they must never change once released.
