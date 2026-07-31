# axis task runner
set shell := ["scripts/hermetic-test-runner.sh", "sh", "-cu"]

# Run tests
test: docs-next-translation-parity
    scripts/hermetic-test-runner.sh cargo nextest run --locked --status-level fail --final-status-level fail --failure-output final --success-output never
    scripts/hermetic-test-runner.sh python3 -m unittest scripts.test_agent_detection_manifest_check scripts.test_axis_link_schema scripts.test_changelog scripts.test_communication_inventory scripts.test_docs_translation_parity scripts.test_preview scripts.test_vendor_libghostty_vt scripts.test_vendor_portable_pty
    scripts/test_hermetic_test_runner.sh
    just integration-assets-test
    just plugin-marketplace-test

# Run one nextest filter, e.g. `just test-one codex_stale_working`
test-one filter:
    scripts/hermetic-test-runner.sh cargo nextest run --locked "{{filter}}" --status-level fail --final-status-level fail --failure-output final --success-output never

# Opt-in live systemd/cgroup integration using only the repository test binary
live-governance-test:
    AXIS_LIVE_SYSTEMD_TEST=1 scripts/test_live_systemd_governance.sh

# Check formatting without compiling the project
fmt-check:
    cargo fmt --check

# Run local lint checks
lint: fmt-check
    cargo clippy --all-targets --locked -- -D warnings

# Verify unreleased localized docs match the English heading structure
docs-next-translation-parity:
    python3 scripts/docs_translation_parity.py --docs-root docs/next/website/src/content/docs

# Run PR CI checks
ci filter='all()': lint communication-inventory link-schema-check docs-next-translation-parity
    scripts/hermetic-test-runner.sh cargo nextest run --locked -E "{{filter}}" --status-level fail --final-status-level slow --failure-output final --success-output never
    scripts/test_hermetic_test_runner.sh
    just integration-assets-test
    just plugin-marketplace-test

# Run Windows target lint from Unix/macOS to catch cfg(windows) compile and clippy failures before CI
windows-lint:
    rustup target add x86_64-pc-windows-msvc
    LIBGHOSTTY_VT_SIMD=false cargo clippy --bin axis --locked --target x86_64-pc-windows-msvc -- -D warnings

# Verify the reviewed communication inventory and architecture guard
communication-inventory:
    scripts/hermetic-test-runner.sh python3 scripts/communication_inventory.py --check
    scripts/hermetic-test-runner.sh python3 -m unittest scripts.test_communication_inventory

# Regenerate the committed Axis Link Rust, descriptor, ProtoJSON, JSON Schema, and contract docs
link-schema:
    AXIS_UPDATE_API_SCHEMA=1 cargo test --locked --bin axis api::schema::tests::generated_protocol_schema_artifact_is_current -- --exact
    python3 scripts/axis_link_api_schema.py
    cargo run --manifest-path tools/link-schema/Cargo.toml --locked --package axis-link-schema

# Prove generation is byte-for-byte clean and run schema/external-consumer conformance
link-schema-check:
    cargo test --locked --bin axis api::schema::tests::generated_protocol_schema_artifact_is_current -- --exact
    python3 scripts/axis_link_api_schema.py --check
    cargo run --manifest-path tools/link-schema/Cargo.toml --locked --package axis-link-schema -- --check
    scripts/hermetic-test-runner.sh python3 -m unittest scripts.test_axis_link_schema

# Regenerate into a synthetic baseline; git staging/commit state is irrelevant.
link-schema-clean-diff:
    @tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT; \
    python3 scripts/axis_link_api_schema.py --out-root "$tmp"; \
    for path in proto/axis_link_v1_api.proto proto/axis_link_v1_validation.json src/protocol/axis_link_v1/operation_api_contract.rs; do diff -u "$path" "$tmp/$path"; done; \
    cargo run --manifest-path tools/link-schema/Cargo.toml --locked --package axis-link-schema -- --out-root "$tmp"; \
    for path in src/protocol/generated/axis.link.v1.rs src/protocol/generated/axis.link.v1.serde.rs src/protocol/generated/axis.link.v1.newer.rs proto/generated/axis_link_v1_descriptor.bin proto/generated/SHA256SUMS docs/next/schema/axis-link-v1.schema.json docs/next/schema/axis-link-v1-inventory-map.json docs/next/schema/axis-link-v1-architecture-allowlist.json docs/next/schema/fixtures/client-hello.bin docs/next/schema/fixtures/client-hello.json docs/next/schema/fixtures/pane-neighbor.json docs/next/AXIS_LINK_V1_PROTOCOL.md docs/next/AXIS_LINK_V1_SCHEMA_AUDIT.md; do cmp "$path" "$tmp/$path" || { echo "Axis Link regeneration drift: $path"; exit 1; }; done

# Compile only the committed generated artifacts across the supported target families
link-schema-targets:
    rustup target add x86_64-unknown-linux-gnu x86_64-unknown-linux-musl aarch64-apple-darwin x86_64-pc-windows-msvc
    cargo check --manifest-path tools/link-schema/Cargo.toml --locked --package axis-link-schema-smoke --target x86_64-unknown-linux-gnu
    cargo check --manifest-path tools/link-schema/Cargo.toml --locked --package axis-link-schema-smoke --target x86_64-unknown-linux-musl
    cargo check --manifest-path tools/link-schema/Cargo.toml --locked --package axis-link-schema-smoke --target aarch64-apple-darwin
    cargo check --manifest-path tools/link-schema/Cargo.toml --locked --package axis-link-schema-smoke --target x86_64-pc-windows-msvc

# Check formatting + run unit tests + Windows target lint + maintenance script tests
check: ci windows-lint link-schema-targets
    scripts/hermetic-test-runner.sh python3 -m unittest scripts.test_agent_detection_manifest_check scripts.test_axis_link_schema scripts.test_changelog scripts.test_communication_inventory scripts.test_docs_translation_parity scripts.test_preview scripts.test_vendor_libghostty_vt scripts.test_vendor_portable_pty
    @echo "docs reminder: if this changes user-facing behavior, make sure the relevant release docs are updated or called out before release."

# Install repo-local git hooks
install-hooks:
    git config core.hooksPath .githooks
    chmod +x .githooks/pre-commit
    chmod +x .githooks/commit-msg
    @echo "installed git hooks from .githooks"

# Build release binary
build:
    cargo build --release --locked

# Build an identifiable development binary under .local/dev-builds/
dev-build:
    scripts/dev-build.sh

# Build the website and documentation
website-build:
    cd website && bun install --frozen-lockfile && bun run build

# Test bundled agent integration assets
integration-assets-test:
    scripts/hermetic-test-runner.sh bun test src/integration/assets/axis-agent-state.test.ts

# Run plugin marketplace Worker tests
plugin-marketplace-test:
    scripts/hermetic-test-runner.sh sh -c 'cd workers/plugin-marketplace && exec bun test'

# Build the vendored libghostty-vt source dist
build-libghostty-vt:
    scripts/build_vendored_libghostty_vt.sh

# Check that release docs and changelog have been finalized from docs/next before release
release-docs-check:
    python3 scripts/agent_detection_manifest_check.py --require-website
    @for file in README.md CHANGELOG.md; do \
        if ! diff -u "$file" "docs/next/$file"; then \
            echo "error: $file differs from docs/next/$file; finalize release docs before releasing"; \
            exit 1; \
        fi; \
    done
    @for file in CONFIGURATION.md INTEGRATIONS.md SOCKET_API.md; do \
        if [ -e "$file" ]; then \
            echo "error: $file was replaced by website docs; remove the root copy"; \
            exit 1; \
        fi; \
    done
    @test -d docs/next/website/src/content/docs
    @for file in website/src/content/docs/*.mdx; do \
        staged="docs/next/website/src/content/docs/$(basename "$file")"; \
        if [ ! -f "$staged" ]; then \
            echo "error: $staged is missing; docs/next/website/src/content/docs must mirror website/src/content/docs"; \
            exit 1; \
        fi; \
        if ! diff -u "$file" "$staged"; then \
            echo "error: $file differs from $staged; finalize website docs before releasing"; \
            exit 1; \
        fi; \
    done
    @for file in docs/next/website/src/content/docs/*.mdx; do \
        released="website/src/content/docs/$(basename "$file")"; \
        if [ ! -f "$released" ]; then \
            echo "error: $file has no matching released website doc"; \
            exit 1; \
        fi; \
    done
    @for file in website/src/content/docs/*.mdx; do \
        for locale in ja zh-cn; do \
            translated="website/src/content/docs/$locale/$(basename "$file")"; \
            if [ ! -f "$translated" ]; then \
                echo "error: $translated is missing; translate stable docs before releasing"; \
                exit 1; \
            fi; \
        done; \
    done
    @for file in website/src/content/docs/ja/*.mdx website/src/content/docs/zh-cn/*.mdx; do \
        released="website/src/content/docs/$(basename "$file")"; \
        if [ ! -f "$released" ]; then \
            echo "error: $file has no matching english doc; remove the stale translation"; \
            exit 1; \
        fi; \
    done
    python3 scripts/docs_translation_parity.py --docs-root website/src/content/docs

# Mandatory package/release gate: rescan production communication sites and generated architecture.
axis-link-cutover-release-guard: communication-inventory link-schema-check

# Prepare the release commit without tagging or pushing (usage: just release-prepare 0.1.1)
release-prepare version: axis-link-cutover-release-guard
    @printf '%s\n' '{{version}}' | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || { \
        echo "error: version must look like 0.6.6 without a v prefix"; \
        exit 1; \
    }
    @if [ -n "$(git status --porcelain)" ]; then \
        echo "error: commit your changes first"; \
        exit 1; \
    fi
    @git fetch origin master --tags
    @if git rev-parse "v{{version}}" >/dev/null 2>&1; then \
        echo "error: tag v{{version}} already exists"; \
        exit 1; \
    fi
    just release-docs-check
    python3 scripts/changelog.py prepare --version {{version}}
    cp CHANGELOG.md docs/next/CHANGELOG.md
    sed -i.bak 's/^version = ".*"/version = "{{version}}"/' Cargo.toml && rm -f Cargo.toml.bak
    cargo update -p axis --offline
    just check
    git add CHANGELOG.md docs/next/CHANGELOG.md Cargo.toml Cargo.lock
    git diff --cached --quiet || git commit -m "release: v{{version}}"
    @echo "v{{version}} release commit prepared. Review it, then run: just release-publish {{version}}"

# Tag and push an already-prepared release commit (usage: just release-publish 0.1.1)
release-publish version:
    @printf '%s\n' '{{version}}' | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || { \
        echo "error: version must look like 0.6.6 without a v prefix"; \
        exit 1; \
    }
    @if [ -n "$(git status --porcelain)" ]; then \
        echo "error: working tree must be clean before publishing"; \
        exit 1; \
    fi
    @branch="$(git branch --show-current)"; \
    if [ "$branch" != "master" ]; then \
        echo "error: release-publish must run from master, got $branch"; \
        exit 1; \
    fi
    @git fetch origin master --tags
    @if git rev-parse "v{{version}}" >/dev/null 2>&1; then \
        echo "error: tag v{{version}} already exists"; \
        exit 1; \
    fi
    @cargo_version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"; \
    if [ "$cargo_version" != "{{version}}" ]; then \
        echo "error: Cargo.toml version $cargo_version does not match {{version}}"; \
        exit 1; \
    fi
    just release-docs-check
    python3 scripts/changelog.py extract --version {{version}} --output /tmp/axis-release-notes-check.md
    rm -f /tmp/axis-release-notes-check.md
    @local_head="$(git rev-parse HEAD)"; \
    remote_head="$(git rev-parse origin/master)"; \
    if ! git merge-base --is-ancestor "$remote_head" "$local_head"; then \
        echo "error: origin/master is not an ancestor of HEAD; pull or rebase before publishing"; \
        exit 1; \
    fi; \
    if [ "$local_head" != "$remote_head" ]; then \
        echo "pushing release commit to origin/master"; \
        git push origin HEAD:master; \
    fi
    git tag -a v{{version}} -m "v{{version}}"
    git push origin v{{version}}
    @echo "v{{version}} released — GitHub Actions building binaries and updating website/latest.json"

# Prepare, verify, tag, push, and trigger the GitHub Release workflow (usage: just release 0.1.1)
release version:
    just release-prepare {{version}}
    just release-publish {{version}}

# Print default config
default-config:
    scripts/hermetic-test-runner.sh cargo run --release --locked -- --default-config
