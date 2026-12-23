class EnoWasm < Formula
  desc "Standalone WebAssembly edition of Eno.js"
  homepage "https://github.com/eno-sh/enojs"
  version "0.1.0"
  license "MIT"

  on_linux do
    on_intel do
      url "https://github.com/eno-sh/enojs/releases/download/v0.1.0/eno-0.1.0-wasm-linux-x86_64.tar.gz"
      sha256 "0f5f6438c7ecdacf9423d5b0ea8291b6069beac79d8808aba927bcbd504fc0ef"
    end
    on_arm do
      url "https://github.com/eno-sh/enojs/releases/download/v0.1.0/eno-0.1.0-wasm-linux-aarch64.tar.gz"
      sha256 "660848cdc2b6c05bf6ec5b29aa6328b967dcdd8160f9758a12c2f4eddae1f7a9"
    end
  end

  on_macos do
    on_intel do
      url "https://github.com/eno-sh/enojs/releases/download/v0.1.0/eno-0.1.0-wasm-macos-x86_64.tar.gz"
      sha256 "cd4b404857b2e1dc847d00018b579a8b68e5fcad41e022b78845a3af25e155b3"
    end
    on_arm do
      url "https://github.com/eno-sh/enojs/releases/download/v0.1.0/eno-0.1.0-wasm-macos-aarch64.tar.gz"
      sha256 "55c418a48e02b3d2af5749bc54ae8966a243911a9f633d08340cbc777e7c93a2"
    end
  end

  depends_on "openssl@3"

  def install
    bin.install "eno" => "eno-wasm"
  end

  test do
    assert_match "wasm", shell_output("#{bin}/eno-wasm --version")
  end
end
