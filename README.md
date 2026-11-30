# Ferry

A small macOS app for moving files between this Mac and your SSH servers over SFTP.

- Save multiple remotes (SSH agent, key file, or password), or import them from `~/.ssh/config`.
- Two panes — this Mac and the remote — with upload/download of files and whole folders.
- Drag files from Finder onto the remote pane to upload.
- Transfer queue with progress, speed and cancel; each transfer uses its own connection,
  so browsing stays responsive.
- Remote actions: new folder, rename, delete (recursive).

Security: host keys are checked against `~/.ssh/known_hosts` (unknown hosts ask for
confirmation with the fingerprint; changed keys are refused). Passwords and passphrases are
stored only in the macOS Keychain. Saved remotes live in
`~/Library/Application Support/dev.ferry.app/remotes.json`.

## Build

```bash
npm install
npm run tauri build        # → src-tauri/target/release/bundle/macos/Ferry.app
npm run tauri dev          # development with hot reload
```

## Tests

```bash
cd src-tauri
cargo test                                   # unit tests
FERRY_TEST_HOST=host FERRY_TEST_USER=user FERRY_TEST_KEY=~/.ssh/id_ed25519 \
  cargo test -- --ignored live               # real server: connect, list, upload/download round trip
```
