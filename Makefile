.PHONY: all build test app run-app install mcp-config clean

all: app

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

clean:
	rm -rf dist core/target app/.build
