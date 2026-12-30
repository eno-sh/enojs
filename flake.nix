{
  description = "Eno.js runtime editions for Linux and macOS";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-26.05-darwin";

  outputs = { self, nixpkgs }:
    let
      version = "0.1.1-alpha";
      editions = {
        go = {
          x86_64-linux = "ac0fced33d23c7429fd9ff86ffd611f400e5544c4f0fafd38cfc5ffb8344f57e";
          aarch64-linux = "f6700a5b0bd34ee37c5c0abe5db556b36221c6c45e74b1ae5468ab5b4dafc86e";
          x86_64-darwin = "abea0da3dcb8cea9fca6e2b468517aab986286d8a043a3a761470de00fd28d46";
          aarch64-darwin = "d228ab37b0fd35836e5547e9ce9719602aa8e853ef7765c2e27887700e27edac";
        };
        wasm = {
          x86_64-linux = "04f5e9e2e3c912033768d2c003757011ddcbd047c67013a6addf57a33227c18a";
          aarch64-linux = "3681c7d5165d22a28c62f49b184503c36501e22c3f7fc5b784459e9d787fd6bc";
          x86_64-darwin = "c905c03f901033f35e4b34fc8d956a779dba126e5447c14bd7c2e7e0d97a13f1";
          aarch64-darwin = "a0c2898a126fffbedf36afacdb602f2921de20740174ebabf33bfa5a897b2701";
        };
        core = {
          x86_64-linux = "ac0fced33d23c7429fd9ff86ffd611f400e5544c4f0fafd38cfc5ffb8344f57e";
          aarch64-linux = "f6700a5b0bd34ee37c5c0abe5db556b36221c6c45e74b1ae5468ab5b4dafc86e";
          x86_64-darwin = "abea0da3dcb8cea9fca6e2b468517aab986286d8a043a3a761470de00fd28d46";
          aarch64-darwin = "d228ab37b0fd35836e5547e9ce9719602aa8e853ef7765c2e27887700e27edac";
        };
        core-ai = {
          x86_64-linux = "42ab4c96c6ed0090b7d82af29ee668c4d1bf60aa47288a3c8bf7163265de49f0";
          aarch64-linux = "014fd93f671fae1b538765ff6de1585170c849ff9c60b58c8b76557d62060d77";
          x86_64-darwin = "c1ad8c24f9e5a5b806645f7ee997112aaeaeb087fdce7e5efd2ab4ed80383a51";
          aarch64-darwin = "fdedc0767f1dd12fd2860df27d408f1b274057c6604399b0627efdf4060914a7";
        };
        core-container = {
          x86_64-linux = "b078d61acda0b7d1480d25514ba1b2d66faa7a84f23529fb0d3b145036fb780e";
          aarch64-linux = "d319f78d102b216ee8fee2968abd9fad4ae0b006540dc4339cc0786f07ed9025";
          x86_64-darwin = "ddf0b58dab8285a58a4a42aed994baa7733c6d9dd3b946e401df869b22048452";
          aarch64-darwin = "6c895575362913e246f174e1b6466b8f62858985b60d9e43d755b548e269ed7b";
        };
        epic = {
          x86_64-linux = "375507f3ee6e66b67d4e95791dd2e0fa86732c83f35f9c5a56098b8fbfb224a8";
          aarch64-linux = "d893249692187e1b9e58d3466da78803f032ea4165727afcc6a15582de4d16e1";
          x86_64-darwin = "05b8bb924ee29ed1c3725b9e5b284ae53b8d5a14e26688e3bbbbc736529d66e3";
          aarch64-darwin = "2206fd2938def88eae9d6a16188a114e018706496227c1ee09bd25e586a7172e";
        };
      };
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      mkEdition = system: edition: hash:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          os = if pkgs.stdenv.isDarwin then "macos" else "linux";
          arch = if pkgs.stdenv.isAarch64 then "aarch64" else "x86_64";
          artifactEdition = if edition == "core" then "go" else edition;
          archive = "eno-${version}-${artifactEdition}-${os}-${arch}.tar.gz";
          runtime = pkgs.stdenv.mkDerivation {
            pname = "eno-${edition}";
            inherit version;
            src = pkgs.fetchurl {
              url = "https://github.com/eno-sh/enojs/releases/download/v${version}/${archive}";
              sha256 = hash;
            };
            sourceRoot = ".";
            nativeBuildInputs = pkgs.lib.optionals pkgs.stdenv.isLinux [ pkgs.autoPatchelfHook ];
            buildInputs = pkgs.lib.optionals pkgs.stdenv.isLinux [
              pkgs.stdenv.cc.cc.lib
              pkgs.openssl
              pkgs.zlib
              pkgs.zstd
            ];
            dontBuild = true;
            dontStrip = true;
            installPhase = ''
              runHook preInstall
              install -Dm755 eno "$out/bin/eno"
              cp -a lib "$out/lib"
              if [ -d ggml-backends ]; then cp -a ggml-backends "$out/"; fi
              install -Dm644 LICENSE "$out/share/licenses/eno-${edition}/LICENSE"
              runHook postInstall
            '';
            doInstallCheck = true;
            installCheckPhase = ''
              "$out/bin/eno" --version | grep -F "${version}"
              ${if edition == "wasm" then ''
                # A minimal WASI command exporting a no-op _start.
                printf '\000asm\001\000\000\000\001\004\001\140\000\000\003\002\001\000\007\012\001\006_start\000\000\012\004\001\002\000\013' > hello.wasm
                "$out/bin/eno" hello.wasm
              '' else ''
                echo 'const x: number = 42; console.log(x);' > hello.ts
                "$out/bin/eno" run hello.ts | grep -Fx 42
              ''}
            '';
            meta = {
              description = "Eno.js ${edition} runtime";
              homepage = "https://eno.js.org";
              mainProgram = "eno";
              platforms = builtins.attrNames editions.${edition};
            };
          };
        in runtime;
      packageSet = system:
        let
          available = builtins.filter
            (edition: builtins.hasAttr system editions.${edition})
            (builtins.attrNames editions);
          packages = builtins.listToAttrs (map (edition: {
            name = edition;
            value = mkEdition system edition editions.${edition}.${system};
          }) available);
        in packages // { default = packages.go; };
    in {
      packages = builtins.listToAttrs (map (system: {
        name = system;
        value = packageSet system;
      }) systems);
    };
}
