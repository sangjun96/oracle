HOST ?=
USER ?=
KEY  ?=
-include $(CURDIR)/config.mk

PROFILE ?= release

define require-app
	@if [ -z "$(APP)" ]; then \
		echo "Error: APP is required. Example: make $@ APP=hello" >&2; \
		exit 1; \
	fi
endef

define require-ssh
	@if [ -z "$(HOST)" ] || [ -z "$(USER)" ] || [ -z "$(KEY)" ]; then \
		echo "Error: HOST, USER, and KEY must be set in config.mk or via make variables." >&2; \
		exit 1; \
	fi
endef

.PHONY: ssh ssh-shpool \
        build-builder build build-all deploy undeploy run logs status new clean-cache

ssh:
	$(require-ssh)
	ssh -i "$(KEY)" $(USER)@$(HOST)

ssh-shpool:
	$(require-ssh)
	ssh -i "$(KEY)" -t -o ServerAliveInterval=60 -o ServerAliveCountMax=5 $(USER)@$(HOST) "shpool attach main"

build-builder:
	"$(CURDIR)/scripts/build-builder.sh"

build:
	$(require-app)
	PROFILE="$(PROFILE)" "$(CURDIR)/scripts/build-app.sh" "$(APP)"

build-all:
	PROFILE="$(PROFILE)" "$(CURDIR)/scripts/build-app.sh" --all

deploy: build
	$(require-ssh)
	HOST="$(HOST)" USER="$(USER)" KEY="$(KEY)" "$(CURDIR)/scripts/deploy-app.sh" "$(APP)"

undeploy:
	$(require-app)
	$(require-ssh)
	HOST="$(HOST)" USER="$(USER)" KEY="$(KEY)" "$(CURDIR)/scripts/undeploy-app.sh" "$(APP)" $(if $(filter 1 true yes,$(PURGE)),--purge,)

run:
	$(require-app)
	$(require-ssh)
	ssh -i "$(KEY)" $(USER)@$(HOST) "/usr/local/bin/$(APP)"

logs:
	$(require-app)
	$(require-ssh)
	ssh -i "$(KEY)" -t $(USER)@$(HOST) "journalctl --user -u $(APP) -f"

status:
	$(require-ssh)
	ssh -i "$(KEY)" $(USER)@$(HOST) \
		'echo "=== /usr/local/bin ==="; ls -lh /usr/local/bin; echo ""; echo "=== systemd user services ==="; systemctl --user list-units --type=service --all --no-pager'

new:
	$(require-app)
	"$(CURDIR)/scripts/new-app.sh" "$(APP)" $(if $(filter 1 true yes,$(SERVICE)),--service,)

clean-cache:
	docker volume rm -f oracle-cargo-registry oracle-cargo-git oracle-rust-target-amd64
