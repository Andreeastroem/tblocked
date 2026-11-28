Yes, it's easy to publish releases on GitHub. I'm answering from general knowledge, not from the repo, so check the details below against your setup.

**Quickest route (about 10 minutes, no CI)**
1. Build a real app bundle. `scripts/bundle.sh` makes a symlink to `target/release/tblocked`, which only works on your machine. For distribution it needs a variant that copies the binary into `tblocked.app/Contents/MacOS/`. I'd add a `--dist` flag for that. You'd also want an `.icns` icon, since there isn't one yet.
2. Zip it with `ditto -c -k --keepParent tblocked.app tblocked-0.1.0-arm64.zip`.
3. Tag and publish: `git tag v0.1.0 && git push --tags && gh release create v0.1.0 tblocked-0.1.0-arm64.zip --notes "…"`.

**The real obstacle is Gatekeeper, not GitHub.** An unsigned app downloaded from the web is blocked on macOS. People have to right-click → Open, or run `xattr -dr com.apple.quarantine tblocked.app`.
- **Friends and you:** that's acceptable. Put the one-liner in the release notes.
- **Anyone else:** you need an Apple Developer ID (about $99/year), then sign and notarize (`codesign`, `notarytool`, `stapler`). That is the only way to get a smooth double-click install.

**Architecture:** `cargo build` on an Apple Silicon Mac gives an arm64-only binary. For Intel Macs too, build both targets and combine them with `lipo` into a universal binary. If it's only for you and your friends on M-series Macs, skip this.

**Should you build CI?** Not yet. A manual release is fine until you cut one every week or two. When you want it:
- **Trigger:** a GitHub Actions workflow on `v*` tags.
- **Runner:** `macos-14` (Apple Silicon).
- **Steps:** run tests, build release, bundle, zip, upload with `gh release upload`. If you sign, store the certificate and notarization credentials as repo secrets.
- **Cost:** macOS runners are free for public repos. On private repos they use minutes at a 10× multiplier.
- **Beyond CI:** a Homebrew cask in your own tap (`brew install --cask you/tap/tblocked`) is the nicest install experience once the zip URL is stable. `cargo-dist` can automate releases, but it's aimed at command-line binaries rather than `.app` bundles, so I'd skip it here.

**Project-specific things to check before sharing:**
- **License:** the project is PolyForm Noncommercial. Say so in the release notes, since people will wonder.
- **Self-contained binary:** I can't confirm from here that the binary carries everything it needs (the zsh integration files, for example). Test the zipped app on a clean account, or at least with `HOME` pointed at an empty folder.
- **Plugins:** plugins you write need `python3`, which macOS provides only via the Xcode command line tools. Mention it.

