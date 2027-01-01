SHELL := /bin/sh
.DEFAULT_GOAL := help

UNAME_S := $(shell uname -s)
ifeq ($(UNAME_S),Darwin)
  HOST_TARGET := macos
  RELEASE_RUSTFLAGS := -C link-arg=-Wl,-dead_strip
else ifeq ($(UNAME_S),Linux)
  HOST_TARGET := linux
  RELEASE_RUSTFLAGS := -C link-arg=-Wl,--gc-sections
else
  HOST_TARGET := windows
  RELEASE_RUSTFLAGS :=
endif

TARGET ?= $(HOST_TARGET)
OUT_DIR ?= .nsh/out
CARGO_TARGET_DIR ?= $(CURDIR)/target
export CARGO_TARGET_DIR

DEV_HOME ?= $(HOME)/.marklet-dev
DEV_PORT ?= 17891
PORT ?=
SIGN ?=
ARCH ?=
OFFLINE ?=
CLI_FEATURES ?= --features sql-remote
RUNNER_OPT_LEVEL ?= s

ifeq ($(OFFLINE),1)
  CARGO_OFFLINE_FLAG := --offline
  export CARGO_NET_OFFLINE := true
else
  CARGO_OFFLINE_FLAG :=
endif

NSH_DEV_ARGS := --target $(TARGET)
ifneq ($(strip $(PORT)),)
  NSH_DEV_ARGS += --port $(PORT)
endif

NSH_PKG_ARGS := --target $(TARGET) --out $(OUT_DIR)
ifneq ($(strip $(SIGN)),)
  NSH_PKG_ARGS += --sign "$(SIGN)"
endif
ifneq ($(strip $(ARCH)),)
  NSH_PKG_ARGS += --arch "$(ARCH)"
endif

CARGO_VERSION := $(shell sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
VERSION ?= $(CARGO_VERSION)
NORM_VERSION := $(patsubst v%,%,$(strip $(VERSION)))

.PHONY: help dev dev-isolated example-db check test test-rust test-ui test-native build cli daemon widgets-macos bundle-app bundle bloat bench sync-version bump tag release nightly clean

help:
	@printf "Marklet Makefile (host target: %s, version: %s)\n\n" "$(TARGET)" "$(NORM_VERSION)"
	@printf "Usage:\n"
	@printf "  make dev             启动原生宿主热重载应用（使用隔离 dev DB: %s, 端口: %s）\n" "$(DEV_HOME)" "$(DEV_PORT)"
	@printf "  make dev-isolated    使用临时隔离 MARKLET_HOME 启动热重载应用\n"
	@printf "  make example-db      从 data/seed.sql 重新生成 examples/data-qa-workspace/data/orders.db\n"
	@printf "  make check           依次运行 Rust 检查、NSH 类型检查及示例工作流静态校验\n"
	@printf "  make test            依次运行全部 Rust 测试与隔离无头 UI 端到端测试\n"
	@printf "  make test-rust       仅运行 Rust 工作区单元与集成测试 (cargo test)\n"
	@printf "  make test-ui         仅运行隔离无头端到端 UI 测试 (nsh test)\n"
	@printf "  make test-native     在原生桌面窗口运行隔离端到端 UI 测试 (nsh test --target %s)\n" "$(TARGET)"
	@printf "  make build           编译 NSH 应用产物与 Debug 版 marklet CLI\n"
	@printf "  make cli             编译 Release 版 marklet CLI 二进制（含路径重映射裁剪）\n"
	@printf "  make daemon          启动独立开发后台守护进程 (marklet serve --port %s)\n" "$(DEV_PORT)"
	@printf "  make bundle-app      仅打包当前系统桌面安装包到 OUT_DIR (%s)\n" "$(OUT_DIR)"
	@printf "  make bundle          打包当前系统桌面应用 (nsh package) + Release CLI\n"
	@printf "  make bloat           按 crate 统计 Release CLI 二进制体积占比 (cargo bloat)\n"
	@printf "  make bench           运行 Release 性能基准对比测试 (scripts/perf-bench.sh)\n"
	@printf "  make sync-version    将 Cargo.toml 版本号 (%s) 同步到 nsh.json、锁文件与 README\n" "$(NORM_VERSION)"
	@printf "  make bump            升级版本号并同步全仓配置 (make bump VERSION=x.y.z)\n"
	@printf "  make tag             校验版本一致性并创建本地注解标签 v%s\n" "$(NORM_VERSION)"
	@printf "  make release         一键升级版本号、提交 commit 并创建标签 (make release VERSION=x.y.z)\n"
	@printf "  make nightly         将 nightly 标签推送到 origin 触发预发布构建\n"
	@printf "  make clean           清理构建输出目录与 Cargo target\n\n"
	@printf "Variables:\n"
	@printf "  TARGET=%s    DEV_HOME=%s    DEV_PORT=%s    OUT_DIR=%s    OFFLINE=1\n" "$(TARGET)" "$(DEV_HOME)" "$(DEV_PORT)" "$(OUT_DIR)"

dev:
	MARKLET_ENV=dev MARKLET_HOME="$(DEV_HOME)" MARKLET_PORT="$(DEV_PORT)" nsh dev $(NSH_DEV_ARGS)

dev-isolated:
	@TMP_HOME=$$(mktemp -d); \
	trap 'rm -rf "$$TMP_HOME"' EXIT INT TERM; \
	printf "Starting isolated Marklet dev session with MARKLET_HOME=%s\n" "$$TMP_HOME"; \
	MARKLET_HOME="$$TMP_HOME" nsh dev $(NSH_DEV_ARGS)

example-db:
	@rm -f examples/data-qa-workspace/data/orders.db examples/data-qa-workspace/data/orders.db-*
	cargo run -p marklet-core $(CARGO_OFFLINE_FLAG) --example seed_sql -- examples/data-qa-workspace/data/orders.db examples/data-qa-workspace/data/seed.sql

check:
	cargo check --workspace --tests $(CARGO_OFFLINE_FLAG)
	nsh check -v
	cargo run -p marklet-cli $(CARGO_OFFLINE_FLAG) -- check --workspace examples/starter-workspace
	cargo run -p marklet-cli $(CARGO_OFFLINE_FLAG) -- check --workspace examples/data-qa-workspace
	@if [ -d examples/composable-qa-workspace ]; then \
		cargo run -p marklet-cli $(CARGO_OFFLINE_FLAG) -- check --workspace examples/composable-qa-workspace; \
	fi

test-rust:
	cargo test --workspace $(CARGO_OFFLINE_FLAG)

test-ui:
	@TMP_HOME=$$(mktemp -d); \
	trap 'rm -rf "$$TMP_HOME"' EXIT INT TERM; \
	MARKLET_HOME="$$TMP_HOME" MARKLET_FORCE_INPROCESS=1 MARKLET_DISABLE_HTTP_BIND=1 MARKLET_KEEP_ENGINE_ALIVE=1 nsh test ./App.test.tsx $$(find src -name '*.test.ts' -o -name '*.test.tsx' | sort)

test-native:
	@TMP_HOME=$$(mktemp -d); \
	trap 'rm -rf "$$TMP_HOME"' EXIT INT TERM; \
	MARKLET_HOME="$$TMP_HOME" MARKLET_FORCE_INPROCESS=1 MARKLET_DISABLE_HTTP_BIND=1 MARKLET_KEEP_ENGINE_ALIVE=1 nsh test --target $(TARGET) ./App.test.tsx

test:
	$(MAKE) test-rust
	$(MAKE) test-ui

build:
	nsh build
	cargo build -p marklet-cli $(CARGO_OFFLINE_FLAG)

cli:
	@cargo_home="$${CARGO_HOME:-$$HOME/.cargo}"; \
	rustup_home="$${RUSTUP_HOME:-$$HOME/.rustup}"; \
	RUSTFLAGS="--remap-path-prefix=$(CURDIR)=. --remap-path-prefix=$$cargo_home=/cargo --remap-path-prefix=$$rustup_home=/rustup $(RELEASE_RUSTFLAGS) $${RUSTFLAGS:-}" \
	cargo build --release -p marklet-cli $(CLI_FEATURES) $(CARGO_OFFLINE_FLAG)

daemon:
	MARKLET_ENV=dev MARKLET_HOME="$(DEV_HOME)" MARKLET_PORT="$(DEV_PORT)" cargo run -p marklet-cli $(CARGO_OFFLINE_FLAG) -- serve --port $(DEV_PORT)

widgets-macos:
	./scripts/build-macos-widgets.sh $(if $(strip $(ARCH)),--arch "$(ARCH)",)

bundle-app:
	@mkdir -p $(OUT_DIR)
	@if [ "$(TARGET)" = "macos" ]; then \
		./scripts/build-macos-widgets.sh $(if $(strip $(ARCH)),--arch "$(ARCH)",); \
	fi
	@cargo_home="$${CARGO_HOME:-$$HOME/.cargo}"; \
	rustup_home="$${RUSTUP_HOME:-$$HOME/.rustup}"; \
	RUSTFLAGS="--remap-path-prefix=$(CURDIR)=. --remap-path-prefix=$$cargo_home=/cargo --remap-path-prefix=$$rustup_home=/rustup $(RELEASE_RUSTFLAGS) $${RUSTFLAGS:-}" \
	CARGO_PROFILE_RUNNER_OPT_LEVEL=$(RUNNER_OPT_LEVEL) CARGO_PROFILE_RUNNER_PANIC=abort CARGO_PROFILE_RUNNER_STRIP=symbols \
	nsh package $(NSH_PKG_ARGS)
	@if [ "$(TARGET)" = "macos" ] && [ -d "$(OUT_DIR)/Marklet.app" ]; then \
		if [ -f "assets/icon.icns" ] && [ -d "$(OUT_DIR)/Marklet.app/Contents/Resources" ]; then \
			cp "assets/icon.icns" "$(OUT_DIR)/Marklet.app/Contents/Resources/AppIcon.icns"; \
		fi; \
		if [ -f "$(OUT_DIR)/Marklet.app/Contents/MacOS/Marklet" ]; then \
			strip -x "$(OUT_DIR)/Marklet.app/Contents/MacOS/Marklet" 2>/dev/null || true; \
		fi; \
		sign_id="$${SIGN:-}"; \
		if [ -z "$$sign_id" ]; then sign_id="-"; fi; \
		if [ -d "$(OUT_DIR)/Marklet.app/Contents/PlugIns/MarkletWidgets.appex" ]; then \
			codesign --force --sign "$$sign_id" --entitlements "macos/MarkletWidgets/MarkletWidgets.entitlements" "$(OUT_DIR)/Marklet.app/Contents/PlugIns/MarkletWidgets.appex"; \
		fi; \
		codesign --force --sign "$$sign_id" "$(OUT_DIR)/Marklet.app"; \
		codesign --verify --deep --strict "$(OUT_DIR)/Marklet.app"; \
	fi

bundle:
	$(MAKE) bundle-app
	$(MAKE) cli
	@printf "\nArtifacts ready:\n  App bundle: %s\n  CLI binary: %s/release/marklet\n" "$(OUT_DIR)" "$(CARGO_TARGET_DIR)"

bloat:
	cargo bloat --release --crates -p marklet-cli $(CLI_FEATURES) $(CARGO_OFFLINE_FLAG)

bench:
	./scripts/perf-bench.sh

sync-version:
	@test -n "$(NORM_VERSION)" || { echo "could not read version from Cargo.toml" >&2; exit 1; }
	@printf '%s\n' "$(NORM_VERSION)" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$$' || { \
		echo "invalid semver version: $(NORM_VERSION)" >&2; exit 1; \
	}
	@sed -i.bak -E 's/^(  "version": *")[^"]*(",?)$$/\1$(NORM_VERSION)\2/' nsh.json && rm -f nsh.json.bak
	@sed -i.bak -E 's/^(export const APP_VERSION = ")[^"]*(";)$$/\1$(NORM_VERSION)\2/' src/lib/appVersion.ts && rm -f src/lib/appVersion.ts.bak
	@sed -i.bak -E 's/^(version = ")[^"]*"$$/\1$(NORM_VERSION)"/' ext/marklet-native/Cargo.toml && rm -f ext/marklet-native/Cargo.toml.bak
	@awk -v ver="$(NORM_VERSION)" '\
		/"name": "marklet-native"/ { in_pkg = 1 } \
		in_pkg && /"version": "/ { sub(/"version": "[^"]*"/, "\"version\": \"" ver "\""); in_pkg = 0 } \
		{ print } \
	' nsh.lock > nsh.lock.tmp && mv nsh.lock.tmp nsh.lock
	@badge_ver=$$(printf '%s' "$(NORM_VERSION)" | sed 's/-/--/g'); \
	for f in README.md README-zh.md; do \
		if [ -f "$$f" ]; then \
			sed -i.bak -E 's|(img\.shields\.io/badge/version-v)[^/]*(-blue\.svg)|\1'"$$badge_ver"'\2|' "$$f" && rm -f "$$f.bak"; \
		fi; \
	done
	@grep -q '^  "version": "$(NORM_VERSION)"' nsh.json || { echo "failed to set version in nsh.json" >&2; exit 1; }
	@grep -q '^export const APP_VERSION = "$(NORM_VERSION)";$$' src/lib/appVersion.ts || { echo "failed to set version in src/lib/appVersion.ts" >&2; exit 1; }
	@grep -q '^version = "$(NORM_VERSION)"$$' ext/marklet-native/Cargo.toml || { echo "failed to set version in ext/marklet-native/Cargo.toml" >&2; exit 1; }
	@awk '/"name": "marklet-native"/{f=1} f&&/"version": "/{print; exit}' nsh.lock | grep -q '"$(NORM_VERSION)"' || { echo "failed to set version in nsh.lock" >&2; exit 1; }
	@cargo metadata --format-version 1 $(CARGO_OFFLINE_FLAG) >/dev/null
	@cargo metadata --format-version 1 --locked $(CARGO_OFFLINE_FLAG) >/dev/null
	@echo "synced version -> $(NORM_VERSION)"

bump:
ifeq ($(origin VERSION),file)
	@echo "usage: make bump VERSION=x.y.z (current: $(CARGO_VERSION))" >&2; exit 1
endif
	@printf '%s\n' "$(NORM_VERSION)" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$$' || { \
		echo "invalid semver version: $(NORM_VERSION) (expected x.y.z)" >&2; exit 1; \
	}
	@sed -i.bak -E 's/^(version = ")[^"]*"$$/\1$(NORM_VERSION)"/' Cargo.toml && rm -f Cargo.toml.bak
	@grep -q '^version = "$(NORM_VERSION)"$$' Cargo.toml || { echo "failed to set version in Cargo.toml" >&2; exit 1; }
	@$(MAKE) sync-version VERSION="$(NORM_VERSION)"

tag:
	@if [ -n "$$(git status --porcelain)" ]; then \
		echo "working tree is dirty — commit or stash changes before make tag" >&2; \
		exit 1; \
	fi
	@cargo_ver=$$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1); \
	if [ "$$cargo_ver" != "$(NORM_VERSION)" ]; then \
		echo "Cargo.toml version ($$cargo_ver) does not match $(NORM_VERSION)" >&2; \
		exit 1; \
	fi
	@grep -q '^  "version": "$(NORM_VERSION)"' nsh.json || { echo "nsh.json version does not match $(NORM_VERSION)" >&2; exit 1; }
	@cargo metadata --format-version 1 --locked $(CARGO_OFFLINE_FLAG) >/dev/null
	git tag -a v$(NORM_VERSION) -m "version $(NORM_VERSION)"
	@echo "created v$(NORM_VERSION) — push it with: git push origin HEAD v$(NORM_VERSION)"

release:
ifeq ($(origin VERSION),file)
	@echo "usage: make release VERSION=x.y.z (current: $(CARGO_VERSION))" >&2; exit 1
endif
	@if [ -n "$$(git status --porcelain)" ]; then \
		echo "working tree is dirty — commit or stash changes before make release" >&2; \
		exit 1; \
	fi
	@if git rev-parse -q --verify "refs/tags/v$(NORM_VERSION)" >/dev/null; then \
		echo "tag v$(NORM_VERSION) already exists" >&2; \
		exit 1; \
	fi
	@$(MAKE) bump VERSION="$(NORM_VERSION)"
	git add Cargo.toml Cargo.lock nsh.json nsh.lock src/lib/appVersion.ts ext/marklet-native/Cargo.toml README.md README-zh.md
	@if ! git diff --cached --quiet; then \
		git commit -m "chore(release): bump version to $(NORM_VERSION)"; \
	fi
	@$(MAKE) tag VERSION="$(NORM_VERSION)"

nightly:
	@if [ -n "$$(git status --porcelain)" ]; then \
		echo "working tree is dirty — commit or stash changes before make nightly" >&2; \
		exit 1; \
	fi
	git tag -f nightly HEAD
	@remote_sha=$$(git ls-remote --tags origin refs/tags/nightly | awk '{print $$1}'); \
	head_sha=$$(git rev-parse HEAD); \
	if [ "$$remote_sha" = "$$head_sha" ]; then \
		git push origin :refs/tags/nightly; \
	fi
	git push -f origin refs/tags/nightly
	@echo "triggered nightly build for $$(git rev-parse --short=7 HEAD)"

clean:
	rm -rf $(OUT_DIR)
	cargo clean
