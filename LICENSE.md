# Licences

minplatform is **GPL-3.0-or-later** (`LICENSE`): every app under `apps/` and every crate under `crates/`, with these
exceptions, which are **MIT OR Apache-2.0** (`LICENSE-MIT`, `LICENSE-APACHE`):

- `crates/min-paths` and `crates/min-paths-ffi`: they shipped that way and a permissive consumer exists (see
  `crates/min-paths/README.md`);
- `crates/min-theme`, `crates/min-i18n`, `crates/min-settings`: permissive since they were made;
- `crates/min-framelink`: the frame link is published for any program to use (row 623);
- `crates/min-ui` and `crates/min-present`: since 2026-12-01 (row 641). The versions published before that day
  stay available under the GPL.

The ring wire contract vendored under `vendor/qcbae` stays **MIT OR GPL-3.0** so that QCBridgeN (MIT, because of the
NDI SDK) can carry the byte layouts without linking anything here. Rationale and the rulings:
`docs/rust-wgpu-port.md` rows 116 (revised 2026-11-07) and 641.
