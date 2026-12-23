class EnoWasm < Formula
  desc "Standalone WebAssembly edition of Eno.js for macOS"
  homepage "https://github.com/eno-sh/enojs"
  version "0.1.0"
  license "MIT"

  on_arm do
    url "https://github.com/eno-sh/enojs/releases/download/v0.1.0/eno-0.1.0-wasm-macos-aarch64.tar.gz"
    sha256 "55c418a48e02b3d2af5749bc54ae8966a243911a9f633d08340cbc777e7c93a2"
  end
  on_intel do
    url "https://github.com/eno-sh/enojs/releases/download/v0.1.0/eno-0.1.0-wasm-macos-x86_64.tar.gz"
    sha256 "cd4b404857b2e1dc847d00018b579a8b68e5fcad41e022b78845a3af25e155b3"
  end
  depends_on :macos
  depends_on "openssl@3"

  def install
    bin.install "eno" => "eno-wasm"
  end

  test do
    assert_match "wasm", shell_output("#{bin}/eno-wasm --version")
  end
end
