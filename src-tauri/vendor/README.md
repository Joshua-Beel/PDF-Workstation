# Changed copy of lopdf

`lopdf/` is lopdf 0.45.0 from crates.io plus `lopdf.patch`, and nothing else. The patch adds memory, time and depth
limits when opening PDFs. It changes no parsing rule: a load returns the same document as the published crate, or
the error `LoadStopped`.

- Base: `https://static.crates.io/crates/lopdf/lopdf-0.45.0.crate`
- SHA-256: `bfffda0fe1ab0157e1a13c14bebd3f28671f2fccb7922f0722ec53926e6922d3`
- License: MIT, see `lopdf/LICENSE`. The copyright stays with lopdf's authors.

## How it fits

`LoadOptions` has one new field, `budget`. The limits themselves are in `src/load_budget.rs`, which also reads the
memory counters from Windows, so lopdf keeps `#![forbid(unsafe_code)]`. The application uses this folder as a path
dependency. The published crate is a development dependency named `lopdf-upstream`, only so that tests can compare
the two.

`node scripts/vendored-lopdf.mjs` checks that the folder equals the published crate plus the patch, byte for byte,
and that the application contains no other lopdf. CI runs it. Do not format or edit the folder without the patch.

The root `.gitattributes` turns line-ending conversion off here. lopdf's own `.gitattributes` inside the folder
outranks it and asks for LF, which every file already has.

## Upstream changes

SM6 checks lopdf's releases and security notices every month and before each release. CI also runs `cargo audit`,
which reports notices for `lopdf-upstream`, the same version.

To move to a new version:

1. Download the new `.crate` file and check its SHA-256 against the crates.io index.
2. Extract it over an empty `lopdf/` folder and apply `lopdf.patch` with `git apply -p1`. Fix what no longer applies,
   and look for new places that read input or take memory.
3. Write the difference between the published crate and the folder to `lopdf.patch`.
4. Update the version and hash here, in `scripts/vendored-lopdf.mjs`, `scripts/dependency-notices.mjs` and
   `src-tauri/Cargo.toml`, then run `node scripts/dependency-notices.mjs`.
5. Run `node scripts/vendored-lopdf.mjs`, the `load_budget_tests` and `pdf_load` tests in debug and release, and
   `scripts/run-native-recovery-gates.ps1`.
