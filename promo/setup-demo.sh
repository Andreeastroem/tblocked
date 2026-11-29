#!/usr/bin/env bash
# Builds the sanitised demo world used for recordings: ~/atlas (git repo with a believable
# history) and ~/atlas/.demo-bin/atlas (a shim for the demo project CLI printing canned output: no real paths or users).
# Remove it again with:  rm -rf ~/atlas
set -euo pipefail
D=$HOME/atlas
[ -e "$D" ] && { echo "$D exists; remove it first" >&2; exit 1; }
mkdir -p "$D/src" "$D/.demo-bin" && cd "$D"
git init -q -b main
export GIT_AUTHOR_NAME=Ada GIT_AUTHOR_EMAIL=ada@example.com GIT_COMMITTER_NAME=Ada GIT_COMMITTER_EMAIL=ada@example.com
printf '[package]\nname = "atlas"\nversion = "0.3.0"\nedition = "2024"\n' > Cargo.toml
printf '# atlas\n\nA small map-tile server.\n' > README.md
printf 'fn main() {\n    // TODO: wire up the tile cache\n    println!("atlas listening on :8080");\n}\n' > src/main.rs
printf 'pub fn tile(z: u8, x: u32, y: u32) -> String { format!("{z}/{x}/{y}.png") }\n' > src/tiles.rs
git add -A
c(){ git commit -q --allow-empty -m "$1"; }
c "init: tile server skeleton"; c "tiles: z/x/y path scheme"; c "cache: LRU for hot tiles"
c "http: serve tiles over hyper"; c "fix: off-by-one at zoom 0"; c "bench: add criterion suite"; c "docs: write the README"
# long log for the fold demo
for i in $(seq 1 340); do printf '2026-11-29T09:%02d:%02d INFO  atlas::tiles  rendered tile 12/%d/%d in %dms\n' $((i/60)) $((i%60)) $((2000+i)) $((1300+i%40)) $((3+i%9)); done > server.log
cat > .demo-bin/atlas <<'SH'
#!/usr/bin/env bash
case "$1" in
build) for c in libc cfg-if serde tokio hyper atlas; do printf '   Compiling %s v1.0.0\n' "$c"; sleep 0.25; done; printf '    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.84s\n' ;;
test) printf 'running 4 tests\ntest cache::lru_evicts_oldest ... ok\ntest tiles::path_scheme ... ok\ntest tiles::zoom_zero ... ok\ntest http::serves_png ... FAILED\n\nfailures:\n    http::serves_png\n\nthread '"'"'http::serves_png'"'"' panicked at src/http.rs:42:9:\nassertion `left == right` failed\n  left: 404\n right: 200\n\ntest result: FAILED. 3 passed; 1 failed\n' >&2; sleep 0.6; exit 101 ;;
*) echo "cargo 1.93.0" ;;
esac
SH
chmod +x .demo-bin/atlas
echo "demo world ready at $D"
# (tb wrapper for the plugin scene is created by hand: see ~/atlas/.demo-bin/tb)
