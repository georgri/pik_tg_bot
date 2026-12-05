BINARY_NAME = pik_tg_bot-app
.DEFAULT_GOAL := run

build:
	cargo build --locked --release
	cp target/release/pik-tg-bot $(BINARY_NAME)

run: build
	./$(BINARY_NAME) -envtype test

build_and_run: run

clean:
	cargo clean
	$(RM) $(BINARY_NAME)

test:
	cargo test --locked

test_coverage:
	cargo llvm-cov --locked

dep:
	cargo fetch --locked

vet:
	cargo check --locked --all-targets

lint:
	cargo clippy --locked --all-targets
