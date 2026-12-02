#!/usr/bin/env bash
# A local Linux VM for the Linux port (FEATURES §13.1), via Lima: Ubuntu 24.04, arm64 (native
# speed on Apple Silicon; CI covers x86_64). The repo is mounted read-only at the same path;
# builds go to ~/tb-target inside the VM, so they never touch the macOS target/.
#
#   scripts/linux-vm.sh up                 create + start + provision (idempotent)
#   scripts/linux-vm.sh check              cargo clippy, as in CI
#   scripts/linux-vm.sh test [args…]       cargo test under xvfb (args go to cargo test)
#   scripts/linux-vm.sh snapshot [png]     run tb headless, copy the PNG to the host
#                                          (default target/linux-snapshot.png)
#   scripts/linux-vm.sh run <cmd…>         run a command in the repo inside the VM
#   scripts/linux-vm.sh shell              interactive shell in the repo
#   scripts/linux-vm.sh stop | delete
set -euo pipefail

VM=tblocked
REPO="$(cd "$(dirname "$0")/.." && pwd)"

exists() { limactl list -q 2>/dev/null | grep -qx "$VM"; }
running() { [ "$(limactl list --format '{{.Status}}' "$VM" 2>/dev/null)" = Running ]; }

# Run a bash snippet in the VM, in the repo, with the Linux build environment.
vm() {
  limactl shell --workdir "$REPO" "$VM" bash -lc "
    export CARGO_TARGET_DIR=\$HOME/tb-target SHELL=/bin/zsh CARGO_TERM_COLOR=always
    . \$HOME/.cargo/env 2>/dev/null || true
    $1"
}

PKGS="build-essential pkg-config curl ca-certificates git zsh xvfb xauth
  mesa-vulkan-drivers libvulkan1 libxkbcommon-x11-0 libx11-xcb1 libxcursor1 libxrandr2 libxi6 fontconfig fonts-dejavu-core fonts-wqy-microhei"

# Re-runs when PKGS changes (the marker holds the list it installed).
provision() {
  vm "
    pkgs='$PKGS'
    [ \"\$(cat ~/.tb-provisioned 2>/dev/null)\" = \"\$pkgs\" ] && exit 0
    sudo apt-get update
    sudo DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \$pkgs
    command -v cargo >/dev/null ||
      curl --proto =https --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal -c clippy
    printf %s \"\$pkgs\" > ~/.tb-provisioned"
}

up() {
  if ! exists; then
    limactl create --name "$VM" --tty=false --vm-type vz --cpus 4 --memory 6 --disk 40 \
      --mount-only "$REPO" template:ubuntu-24.04
  fi
  running || limactl start "$VM"
  provision
}

cmd="${1:-}"; shift || true
case "$cmd" in
  up) up ;;
  check) vm 'cargo clippy --workspace --all-targets --locked -- -D warnings' ;;
  test) vm "xvfb-run -a cargo test --workspace --locked $* -- --test-threads=1" ;;
  snapshot)
    out="${1:-$REPO/target/linux-snapshot.png}"
    vm 'cargo build --locked && : > /tmp/empty.toml &&
        xvfb-run -a "$CARGO_TARGET_DIR/debug/tb" --config /tmp/empty.toml \
          --run "echo hello from linux" --run "ls -la" --exit-after 8 --snapshot /tmp/linux.png'
    mkdir -p "$(dirname "$out")"
    limactl copy "$VM:/tmp/linux.png" "$out"
    echo "snapshot: $out" ;;
  run) vm "$*" ;;
  shell) limactl shell --workdir "$REPO" "$VM" ;;
  stop) limactl stop "$VM" ;;
  delete) limactl delete --force "$VM" ;;
  *) sed -n '2,14p' "$0"; exit 2 ;;
esac
