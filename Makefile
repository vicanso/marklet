SHELL := /bin/sh
.DEFAULT_GOAL := help

UNAME_S := $(shell uname -s)
ifeq ($(UNAME_S),Darwin)
  HOST_TARGET := macos
else ifeq ($(UNAME_S),Linux)
  HOST_TARGET := linux
else
  HOST_TARGET := windows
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

.PHONY: help dev dev-isolated check test test-rust test-ui test-native build cli daemon bundle-app bundle clean

help:
	@printf "Marklet Makefile (host target: %s)\n\n" "$(TARGET)"
	@printf "Usage:\n"
	@printf "  make dev             启动原生宿主热重载应用（使用隔离 dev DB: %s, 端口: %s）\n" "$(DEV_HOME)" "$(DEV_PORT)"
	@printf "  make dev-isolated    使用临时隔离 MARKLET_HOME 启动热重载应用\n"
	@printf "  make check           依次运行 Rust 检查、NSH 类型检查及示例工作流静态校验\n"
	@printf "  make test            依次运行全部 Rust 测试与隔离无头 UI 端到端测试\n"
	@printf "  make test-rust       仅运行 Rust 工作区单元与集成测试 (cargo test)\n"
	@printf "  make test-ui         仅运行隔离无头端到端 UI 测试 (nsh test)\n"
	@printf "  make test-native     在原生桌面窗口运行隔离端到端 UI 测试 (nsh test --target %s)\n" "$(TARGET)"
	@printf "  make build           编译 NSH 应用产物与 Debug 版 marklet CLI\n"
	@printf "  make cli             编译 Release 版 marklet CLI 二进制\n"
	@printf "  make daemon          启动独立开发后台守护进程 (marklet serve --port %s)\n" "$(DEV_PORT)"
	@printf "  make bundle-app      仅打包当前系统桌面安装包到 OUT_DIR (%s)\n" "$(OUT_DIR)"
	@printf "  make bundle          打包当前系统桌面应用 (nsh package) + Release CLI\n"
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

check:
	cargo check --workspace --tests $(CARGO_OFFLINE_FLAG)
	nsh check -v
	cargo run -p marklet-cli $(CARGO_OFFLINE_FLAG) -- check --workspace examples/starter-workspace
	@if [ -d examples/composable-qa-workspace ]; then \
		cargo run -p marklet-cli $(CARGO_OFFLINE_FLAG) -- check --workspace examples/composable-qa-workspace; \
	fi

test-rust:
	cargo test --workspace $(CARGO_OFFLINE_FLAG)

test-ui:
	@TMP_HOME=$$(mktemp -d); \
	trap 'rm -rf "$$TMP_HOME"' EXIT INT TERM; \
	MARKLET_HOME="$$TMP_HOME" MARKLET_FORCE_INPROCESS=1 MARKLET_DISABLE_HTTP_BIND=1 nsh test ./App.test.tsx

test-native:
	@TMP_HOME=$$(mktemp -d); \
	trap 'rm -rf "$$TMP_HOME"' EXIT INT TERM; \
	MARKLET_HOME="$$TMP_HOME" MARKLET_FORCE_INPROCESS=1 MARKLET_DISABLE_HTTP_BIND=1 nsh test --target $(TARGET) ./App.test.tsx

test:
	$(MAKE) test-rust
	$(MAKE) test-ui

build:
	nsh build
	cargo build -p marklet-cli $(CARGO_OFFLINE_FLAG)

cli:
	cargo build --release -p marklet-cli $(CARGO_OFFLINE_FLAG)

daemon:
	MARKLET_ENV=dev MARKLET_HOME="$(DEV_HOME)" MARKLET_PORT="$(DEV_PORT)" cargo run -p marklet-cli $(CARGO_OFFLINE_FLAG) -- serve --port $(DEV_PORT)

bundle-app:
	@mkdir -p $(OUT_DIR)
	nsh package $(NSH_PKG_ARGS)

bundle:
	$(MAKE) bundle-app
	$(MAKE) cli
	@printf "\nArtifacts ready:\n  App bundle: %s\n  CLI binary: %s/release/marklet\n" "$(OUT_DIR)" "$(CARGO_TARGET_DIR)"

clean:
	rm -rf $(OUT_DIR)
	cargo clean
