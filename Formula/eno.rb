class Eno < Formula
  desc "JavaScript, TypeScript and WebAssembly runtime"
  homepage "https://github.com/eno-sh/enojs"
  version "0.1.0"
  license "MIT"

  on_linux do
    on_intel do
      url "https://github.com/eno-sh/enojs/releases/download/v0.1.0/eno-0.1.0-go-linux-x86_64.tar.gz"
      sha256 "18677a87e58f66e73f53b461e8ef1173c01409e8085b73382b688101ff93419d"
    end
    on_arm do
      url "https://github.com/eno-sh/enojs/releases/download/v0.1.0/eno-0.1.0-go-linux-aarch64.tar.gz"
      sha256 "eecdba30a62e90e59bb58d61ba8e98ff5003a3e7389e8de842a08828829a2bd2"
    end
    depends_on "zstd"
  end

  on_macos do
    depends_on "icu4c@79"
    on_arm do
      url "https://github.com/eno-sh/enojs/releases/download/v0.1.0/eno-0.1.0-epic-macos-aarch64.tar.gz"
      sha256 "3ad053afddba509d39d3231825b847da0a7e3ae08965e8088cc14d02a94467e3"
    end
    on_intel do
      url "https://github.com/eno-sh/enojs/releases/download/v0.1.0/eno-0.1.0-go-macos-x86_64.tar.gz"
      sha256 "390a9a040655e83e021ca2d73185c0def55511f61f30f77a8d8624909991ba9f"
    end
  end

  depends_on "openssl@3"

  def install
    libexec.install "eno", "lib"
    libexec.install "ggml-backends" if File.directory?("ggml-backends")
    paths = [libexec/"lib", Formula["openssl@3"].opt_lib]
    if OS.mac?
      paths << Formula["icu4c@79"].opt_lib
      (bin/"eno").write_env_script libexec/"eno", DYLD_LIBRARY_PATH: paths.join(":")
    else
      paths << Formula["zstd"].opt_lib
      (bin/"eno").write_env_script libexec/"eno", LD_LIBRARY_PATH: paths.join(":")
    end
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/eno --version")
    (testpath/"hello.ts").write "const answer: number = 42; console.log(answer);"
    assert_equal "42", shell_output("#{bin}/eno run hello.ts").strip
  end
end
