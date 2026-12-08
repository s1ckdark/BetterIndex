UNAME_S := $(shell uname -s)

.PHONY: all build test app run-app install mcp-config clean linux-build linux-install linux-deb

all: app

ifeq ($(UNAME_S),Darwin)
build:
	cd core && cargo build --release
	cd app && swift build -c release

test:
	cd core && cargo test

app:
	chmod +x scripts/build-app.sh
	./scripts/build-app.sh

run-app: app
	open dist/BetterIndex.app

install: app
	rm -rf /Applications/BetterIndex.app
	cp -R dist/BetterIndex.app /Applications/BetterIndex.app
	mkdir -p "$$HOME/.local/bin"
	ln -sf /Applications/BetterIndex.app/Contents/MacOS/betterindex "$$HOME/.local/bin/betterindex"
	@echo "Installed /Applications/BetterIndex.app and linked ~/.local/bin/betterindex"
	@echo "Run 'betterindex install-agent' to auto-start the background daemon at login."

mcp-config:
	@if [ -x /Applications/BetterIndex.app/Contents/MacOS/betterindex ]; then \
		/Applications/BetterIndex.app/Contents/MacOS/betterindex mcp-config; \
	elif [ -x dist/BetterIndex.app/Contents/MacOS/betterindex ]; then \
		dist/BetterIndex.app/Contents/MacOS/betterindex mcp-config; \
	else \
		cd core && cargo run --quiet -- mcp-config; \
	fi
else
build: linux-build

test:
	cd core && cargo test
	cd linux-app && cargo test

app: linux-build

run-app: linux-build
	./dist/linux/bin/betterindex-app

install: linux-install

mcp-config:
	@if [ -x "$$HOME/.local/bin/betterindex" ]; then \
		"$$HOME/.local/bin/betterindex" mcp-config; \
	elif [ -x /usr/bin/betterindex ]; then \
		/usr/bin/betterindex mcp-config; \
	elif [ -x dist/linux/bin/betterindex ]; then \
		dist/linux/bin/betterindex mcp-config; \
	else \
		cd core && cargo run --quiet -- mcp-config; \
	fi
endif

linux-build:
	chmod +x scripts/build-linux.sh
	./scripts/build-linux.sh

linux-install: linux-build
	chmod +x scripts/install-linux.sh
	./scripts/install-linux.sh

linux-deb: linux-build
	chmod +x scripts/package-deb.sh
	./scripts/package-deb.sh

clean:
	rm -rf dist core/target linux-app/target app/.build
