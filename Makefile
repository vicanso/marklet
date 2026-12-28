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

VERSION := $(shell sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)

.PHONY: help dev dev-isolated example-db check test test-rust test-ui test-native build cli daemon bundle-app bundle bloat bench sync-version tag nightly clean

help:
	@printf "Marklet Makefile (host target: %s, version: %s)\n\n" "$(TARGET)" "$(VERSION)"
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
	@printf "  make sync-version    将 Cargo.toml 版本号 (%s) 同步到 nsh.json 与 ext/marklet-native\n" "$(VERSION)"
	@printf "  make tag             基于当前版本号创建注解标签 v%s\n" "$(VERSION)"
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

bundle-app:
	@mkdir -p $(OUT_DIR)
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
		codesign --force --deep --sign "$$sign_id" "$(OUT_DIR)/Marklet.app"; \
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
	@test -n "$(VERSION)" || { echo "could not read version from Cargo.toml"; exit 1; }
	@sed -i.bak -E 's/^(  "version": *")[^"]*(",?)$$/\1$(VERSION)\2/' nsh.json && rm -f nsh.json.bak
	@sed -i.bak -E 's/^(version = ")[^"]*"/\1$(VERSION)"/' ext/marklet-native/Cargo.toml && rm -f ext/marklet-native/Cargo.toml.bak
	@grep -q '^  "version": "$(VERSION)"' nsh.json || { echo "failed to set version in nsh.json"; exit 1; }
	@echo "synced version -> $(VERSION)"

tag:
	git tag -a v$(VERSION) -m "version $(VERSION)"
	@echo "created v$(VERSION) — push it with: git push origin v$(VERSION)"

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
