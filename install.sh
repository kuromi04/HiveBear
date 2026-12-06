#!/bin/bash
set -euo pipefail

REPO="kuromi04/HiveBear"
INSTALL_DIR="${HIVEBEAR_INSTALL_DIR:-$HOME/.local/bin}"
RELEASE_TAG="${HIVEBEAR_VERSION:-latest}"

main() {
    echo "HiveBear Installer"
    echo "================="
    echo ""

    # Detect OS
    local os os_name
    os="$(uname -s)"
    case "$os" in
        Linux)  os_name="linux" ;;
        Darwin) os_name="macos" ;;
        CYGWIN*|MINGW*|MSYS*)
            echo "Error: Windows is not supported by this installer."
            echo "Please download the Windows installer from:"
            echo "  https://github.com/$REPO/releases/latest"
            exit 1
            ;;
        *)
            echo "Error: Unsupported operating system: $os"
            exit 1
            ;;
    esac

    # Detect architecture
    local arch arch_name
    arch="$(uname -m)"
    case "$arch" in
        x86_64|amd64)   arch_name="x86_64" ;;
        aarch64|arm64)  arch_name="aarch64" ;;
        *)
            echo "Error: Unsupported architecture: $arch"
            exit 1
            ;;
    esac

    # Map to Rust target triple
    local target
    case "${os_name}-${arch_name}" in
        linux-x86_64)   target="x86_64-unknown-linux-gnu" ;;
        linux-aarch64)  target="aarch64-unknown-linux-gnu" ;;
        macos-x86_64)   target="x86_64-apple-darwin" ;;
        macos-aarch64)  target="aarch64-apple-darwin" ;;
        *)
            echo "Error: Unsupported platform: ${os_name}-${arch_name}"
            exit 1
            ;;
    esac

    local base_url
    if [ "$RELEASE_TAG" = "latest" ]; then
        base_url="https://github.com/$REPO/releases/latest/download"
    else
        base_url="https://github.com/$REPO/releases/download/${RELEASE_TAG}"
    fi

    local filename="hivebear-${target}.tar.gz"
    local download_url="${base_url}/${filename}"
    local checksums_url="${base_url}/SHA256SUMS.txt"

    echo "Detected:  $os ($arch_name)"
    echo "Target:    $target"
    echo "Version:   $RELEASE_TAG"
    echo "Install:   $INSTALL_DIR"
    echo ""

    # Create temp directory
    TMPDIR="$(mktemp -d)"
    trap 'rm -rf "$TMPDIR"' EXIT

    # Download binary
    echo "Downloading hivebear..."
    download "$download_url" "$TMPDIR/$filename"

    # Download checksums and verify
    echo "Verifying checksum..."
    download "$checksums_url" "$TMPDIR/SHA256SUMS.txt"
    verify_checksum "$TMPDIR/$filename" "$TMPDIR/SHA256SUMS.txt" "$filename"

    # Extract
    echo "Extracting..."
    if ! tar xzf "$TMPDIR/$filename" -C "$TMPDIR"; then
        echo "Error: Failed to extract $filename. The archive may be corrupted."
        exit 1
    fi

    # Install
    if ! mkdir -p "$INSTALL_DIR"; then
        echo "Error: Cannot create installation directory: $INSTALL_DIR"
        exit 1
    fi

    if [ ! -w "$INSTALL_DIR" ]; then
        echo "Error: Installation directory is not writable: $INSTALL_DIR"
        exit 1
    fi

    cp "$TMPDIR/hivebear" "$INSTALL_DIR/hivebear"
    chmod 755 "$INSTALL_DIR/hivebear"
    echo "Installed hivebear to $INSTALL_DIR/hivebear"

    # Check if INSTALL_DIR is in PATH
    case ":$PATH:" in
        *":$INSTALL_DIR:"*)
            ;;
        *)
            echo ""
            echo "NOTE: $INSTALL_DIR is not in your PATH."
            echo "Add it by appending this to your shell profile (~/.bashrc, ~/.zshrc, ~/.config/fish/config.fish, etc.):"
            echo ""
            echo "  export PATH=\"$INSTALL_DIR:\$PATH\""
            echo ""
            ;;
    esac

    # Verify installation
    local installed_version
    if "$INSTALL_DIR/hivebear" --version >/dev/null 2>&1; then
        installed_version="$("$INSTALL_DIR/hivebear" --version)"
        echo "Verified: $installed_version"
    else
        echo "Warning: Could not verify installation. The binary may require additional dependencies."
    fi

    echo ""
    echo "Welcome to HiveBear! Get started by running:"
    echo ""
    echo "  hivebear quickstart"
    echo ""
}

download() {
    local url="$1"
    local output="$2"
    if command -v curl >/dev/null 2>&1; then
        if ! curl -fsSL "$url" -o "$output"; then
            echo "Error: Failed to download $url"
            exit 1
        fi
    elif command -v wget >/dev/null 2>&1; then
        if ! wget -qO "$output" "$url"; then
            echo "Error: Failed to download $url"
            exit 1
        fi
    else
        echo "Error: Neither curl nor wget found. Please install one and try again."
        exit 1
    fi
}

verify_checksum() {
    local file="$1"
    local checksums_file="$2"
    local filename="$3"

    # Match exact filename in column 2 (with or without leading '*' binary mode marker)
    local expected
    expected="$(awk -v f="$filename" '$2 == f || $2 == "*" f { print $1; exit }' "$checksums_file")"

    if [ -z "$expected" ]; then
        echo "Error: No checksum found for $filename in SHA256SUMS.txt. Aborting."
        exit 1
    fi

    # Compute actual hash (sha256sum on Linux, shasum on macOS)
    local actual
    if command -v sha256sum >/dev/null 2>&1; then
        actual="$(sha256sum "$file" | awk '{print $1}')"
    elif command -v shasum >/dev/null 2>&1; then
        actual="$(shasum -a 256 "$file" | awk '{print $1}')"
    else
        echo "Error: No sha256sum or shasum found. Cannot verify checksum. Aborting."
        exit 1
    fi

    if [ "$expected" != "$actual" ]; then
        echo "Error: Checksum verification failed!"
        echo "  Expected: $expected"
        echo "  Actual:   $actual"
        echo ""
        echo "The downloaded file may be corrupted or tampered with."
        echo "Please try again or download manually from:"
        echo "  https://github.com/$REPO/releases/latest"
        exit 1
    fi

    echo "Checksum OK"
}

main "$@"
