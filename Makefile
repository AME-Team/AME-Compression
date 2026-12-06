.PHONY: install dev build test lint

install:
	npm ci
	npm ci --prefix frontend

dev: install
	npm run tauri dev

build:
	npm run tauri build

test:
	cargo nextest run --workspace
	npm --prefix frontend run test

lint:
	pre-commit run --all-files
