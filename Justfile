default:
    @just --list

# Format all tracked files through prek, without the lint and dependency-update hooks.
fmt:
    @SKIP=ruff-check,oxlint,cargo-update,cargo-clippy prek run --all-files

# Build the release Rust workspace and the web app.
build:
    @bun run build

# Run the API and Vite with live reload for the web app. PostgreSQL must be running.
run:
    @bun run dev

# ── Production (Hetzner VM) ──
# Set TUMBLE_HOST to the SSH target, for example `export TUMBLE_HOST=root@203.0.113.10`.

tumble_host := env_var_or_default("TUMBLE_HOST", "")
tumble_dir := "/opt/tumble"

# Copy the production compose file and server Justfile to the VM, then deploy TAG there.
deploy tag="latest": _require-host sync-deploy
    ssh {{tumble_host}} 'cd {{tumble_dir}} && just deploy {{tag}}'

# Deploy an earlier image by its short commit hash.
rollback tag: _require-host sync-deploy
    ssh {{tumble_host}} 'cd {{tumble_dir}} && just deploy {{tag}}'

# Copy deploy/compose.yaml and deploy/Justfile to the VM without restarting anything.
sync-deploy: _require-host
    scp deploy/compose.yaml {{tumble_host}}:{{tumble_dir}}/compose.yaml
    scp deploy/Justfile {{tumble_host}}:{{tumble_dir}}/Justfile

# Show the running containers and the deployed tag on the VM.
status: _require-host
    ssh {{tumble_host}} 'cd {{tumble_dir}} && just status'

# Follow the production app logs.
logs: _require-host
    ssh -t {{tumble_host}} 'cd {{tumble_dir}} && just logs'

# Run any server recipe on the VM, for example `just remote status`.
remote +recipe: _require-host
    ssh -t {{tumble_host}} 'cd {{tumble_dir}} && just {{recipe}}'

_require-host:
    @[ -n "{{tumble_host}}" ] || { echo "Set TUMBLE_HOST, for example: export TUMBLE_HOST=root@<server-ip>" >&2; exit 1; }
