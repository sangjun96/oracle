# Oracle Ubuntu Rust Workspace

Cross-builds Rust binaries on macOS for Ubuntu `26.04` (`amd64`) via Docker (`linux/amd64` with cached Cargo/target volumes) and deploys to `/usr/local/bin` over SSH.

## Requirements

- **Local**: Docker (`linux/amd64`)
- **Remote**: Ubuntu `26.04` (`amd64`), `sudo` SSH user, outbound HTTPS (needed once by `setup-shpool.sh` to fetch `shpool` systemd units from GitHub)

## Config & Setup

Override `HOST`, `USER`, and `KEY` from `Makefile` in a gitignored `config.mk`:

```makefile
HOST := <server_ip>
USER := ubuntu
KEY  := $(CURDIR)/<key_file>
```

Install `shpool` on the remote host (one-time; no-op if already active, `--force` to reinstall):

```bash
./scripts/setup-shpool.sh
```

## Usage

```bash
make new APP=<name> [SERVICE=1]        # scaffold apps/<name> (+ deploy/systemd/<name>.service)
make build APP=<name> [PROFILE=debug]  # -> dist/<name>
make build-all
make deploy APP=<name>                 # -> /usr/local/bin/<name> (+ systemd --user if defined)
make undeploy APP=<name> [PURGE=1]     # PURGE=1 also deletes ~/apps/<name>
make run APP=<name>
make logs APP=<name>
make status
make ssh | make ssh-shpool             # ssh-shpool attaches to session "main"
make clean-cache                       # remove Cargo/target Docker volumes
```
