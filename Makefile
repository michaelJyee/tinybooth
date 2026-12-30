# Tinybooth — common commands. Run `make` (or `make help`) to list them.

# Find cargo even in shells that haven't loaded ~/.cargo/env yet.
export PATH := $(HOME)/.cargo/bin:$(PATH)
CARGO      ?= $(shell command -v cargo 2>/dev/null || echo $(HOME)/.cargo/bin/cargo)
APP_NAME   := Tinybooth.app
BUNDLE_DIR := target/release/bundle
APP_BUNDLE := $(BUNDLE_DIR)/macos/$(APP_NAME)
APP_ID     := org.tinybooth.desktop
DMG        := $(BUNDLE_DIR)/dmg/Tinybooth.dmg
VERSION    ?= $(shell sed -n 's/^ *"version": "\(.*\)",*$$/\1/p' app/tauri.conf.json | head -1)
ZIP        := $(BUNDLE_DIR)/Tinybooth-$(VERSION)-macos-$(shell uname -m).zip

.DEFAULT_GOAL := help

##@ Run

.PHONY: app
app: ## Run the desktop app
	$(CARGO) run -p tinybooth-app

.PHONY: app-fake
app-fake: ## Run the desktop app with pretend devices (no hardware or permissions)
	TINYBOOTH_FAKE=1 $(CARGO) run -p tinybooth-app

.PHONY: devices
devices: ## List cameras, microphones and screens
	$(CARGO) run -q -p tinybooth-cli -- devices

.PHONY: doctor
doctor: ## Check permissions, devices and the output folder
	$(CARGO) run -q -p tinybooth-cli -- doctor

.PHONY: record
record: ## Record from the CLI, e.g. `make record ARGS="cam:0 mic:0 -d 10s"`
	@test -n "$(ARGS)" || { echo 'usage: make record ARGS="cam:0 mic:0 [-d 10s] [-o DIR]"'; exit 2; }
	$(CARGO) run -q -p tinybooth-cli -- record $(ARGS)

.PHONY: icons
icons: ## Remake the app icon files from app/icons/icon.svg (needs Google Chrome)
	tools/make-icons.sh

.PHONY: preview-ui
preview-ui: ## Open the app's UI in a browser with fake devices (no Rust build)
	@open "$$(tools/preview-ui.sh)" 2>/dev/null || tools/preview-ui.sh

##@ Test

.PHONY: test
test: ## Run every test, including the desktop app's (no hardware needed)
	$(CARGO) test --workspace

.PHONY: test-fast
test-fast: ## Run tests except the desktop app's (quicker to compile)
	$(CARGO) test

.PHONY: test-hw
test-hw: ## Run the tests that talk to real cameras and microphones
	$(CARGO) test --workspace -- --ignored --nocapture

.PHONY: smoke
smoke: ## Record the screen for 3 s and print the result (needs screen permission)
	@rm -rf target/smoke
	$(CARGO) run -q -p tinybooth-cli -- record screen -d 3s -o target/smoke
	@cat target/smoke/*/session.json

.PHONY: test-ui
test-ui: ## Test the window and the phone remote in a browser (needs Node.js)
	@command -v npm >/dev/null || { echo "Node.js is missing: install it from https://nodejs.org"; exit 1; }
	cd app/ui-tests && npm ci --silent && npx playwright install webkit && npx playwright test

##@ Quality

.PHONY: fmt
fmt: ## Format all code
	$(CARGO) fmt --all

.PHONY: fmt-check
fmt-check: ## Fail if code isn't formatted
	$(CARGO) fmt --all --check

.PHONY: lint
lint: ## Run clippy with warnings as errors
	$(CARGO) clippy --workspace --all-targets -- -D warnings

.PHONY: check
check: fmt-check lint test ## Format check, lint and all Rust tests (run before pushing)

.PHONY: docs
docs: ## Build and open the API documentation
	$(CARGO) doc --workspace --no-deps --open

##@ Build

.PHONY: build
build: ## Debug build of everything
	$(CARGO) build --workspace

.PHONY: release
release: ## Optimized build of the CLI and the app binaries
	$(CARGO) build --workspace --release

.PHONY: bundle
bundle: tauri-cli ## Build Tinybooth.app and a .dmg (in target/release/bundle)
	@# Older builds left temporary disk images mounted; let go of them.
	@hdiutil info | awk '/^image-path/ {img=$$0} /\/Volumes\/dmg\./ && img ~ /Tinybooth.*rw\./ {print $$1}' \
		| xargs -n1 hdiutil detach -quiet 2>/dev/null || true
	@rm -f $(BUNDLE_DIR)/macos/rw.*.dmg
	cd app && $(CARGO) tauri build --bundles app
	@# Sign it as "org.tinybooth.desktop" (not as one particular build), so
	@# macOS keeps its camera, microphone and screen permissions after a rebuild.
	codesign --force --deep --sign - --identifier $(APP_ID) \
		--requirements '=designated => identifier "$(APP_ID)"' "$(APP_BUNDLE)"
	@# A plain disk image: the app plus a shortcut to drag it onto.
	@rm -rf $(BUNDLE_DIR)/dmg && mkdir -p $(BUNDLE_DIR)/dmg/staging
	@cp -R "$(APP_BUNDLE)" $(BUNDLE_DIR)/dmg/staging/ && ln -s /Applications $(BUNDLE_DIR)/dmg/staging/Applications
	hdiutil create -quiet -volname Tinybooth -srcfolder $(BUNDLE_DIR)/dmg/staging -format UDZO -ov "$(DMG)"
	@rm -rf $(BUNDLE_DIR)/dmg/staging
	@printf '\nBuilt: %s\n       %s\n' "$(APP_BUNDLE)" "$(DMG)"

.PHONY: install-app
install-app: bundle ## Build Tinybooth.app and copy it to /Applications
	@pgrep -qf "$(APP_NAME)/Contents/MacOS" && { echo "Quit Tinybooth first, then run this again."; exit 1; } || true
	rm -rf "/Applications/$(APP_NAME)"
	cp -R "$(APP_BUNDLE)" /Applications/
	@echo "Installed /Applications/$(APP_NAME)"

.PHONY: zip
zip: bundle ## Build Tinybooth.app and zip it for a GitHub release
	@# ditto (not zip) keeps the app's signature and macOS file details intact.
	ditto -c -k --keepParent "$(APP_BUNDLE)" "$(ZIP)"
	@printf '\nZipped: %s\n' "$(ZIP)"

.PHONY: reset-permissions
reset-permissions: ## Make macOS forget Tinybooth's permissions (it asks again)
	tccutil reset All $(APP_ID)

.PHONY: install-cli
install-cli: ## Install the `tinybooth` command into ~/.cargo/bin
	$(CARGO) install --path crates/cli --locked

##@ Setup & cleanup

.PHONY: setup
setup: ## Check the toolchain and install what's missing
	@command -v $(CARGO) >/dev/null || { echo "Rust is missing: install it from https://rustup.rs"; exit 1; }
	@$(CARGO) --version
	@xcode-select -p >/dev/null 2>&1 || { echo "Installing Xcode command-line tools..."; xcode-select --install; }
	$(dir $(CARGO))rustup component add rustfmt clippy
	@$(MAKE) --no-print-directory tauri-cli
	@echo "Ready. Try: make app-fake"

.PHONY: tauri-cli
tauri-cli: # (internal) install the Tauri bundler if it isn't there yet
	@$(CARGO) tauri --version >/dev/null 2>&1 || $(CARGO) install tauri-cli --version "^2" --locked

.PHONY: clean
clean: ## Delete build output (target/)
	$(CARGO) clean

##@ Help

.PHONY: help
help: ## Show this list
	@awk 'BEGIN {FS = ":.*##"; printf "Usage: make \033[1m<command>\033[0m\n"} \
		/^[a-zA-Z_-]+:.*##/ { printf "  \033[1m%-12s\033[0m %s\n", $$1, $$2 } \
		/^##@/ { printf "\n\033[2m%s\033[0m\n", substr($$0, 5) }' $(MAKEFILE_LIST)
