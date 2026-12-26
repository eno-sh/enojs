{
  description = "Eno.js runtime editions for Linux and macOS";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-26.05-darwin";

  outputs = { self, nixpkgs }:
    let
      version = "0.1.0";
      editions = {
        go = {
          x86_64-linux = "990a6d7c03abfb357b36049277bd91ededa459b115cda70c80d50d74ea8009eb";
          aarch64-linux = "a72ed84d72436aa375294221419a76616eea8d16e063a05f8b55992c9079abb2";
          x86_64-darwin = "5446016dbad1ca0388a77fdfae548a9ba5ff5712a61bcc7ca19d5aec560e7610";
          aarch64-darwin = "f929554741dec095b57ad70bf64a2508bf062d3d95e289dedd28d4a75ae1d5f2";
        };
        wasm = {
          x86_64-linux = "b8b99cc0bc4fda2352b626585f031a43492935f34618284d6a0da071514053ce";
          aarch64-linux = "6cdfb084718418436e2bf823657c6e774b59f99a8c64cef72346e7d3d511113d";
          x86_64-darwin = "cd4b404857b2e1dc847d00018b579a8b68e5fcad41e022b78845a3af25e155b3";
          aarch64-darwin = "55c418a48e02b3d2af5749bc54ae8966a243911a9f633d08340cbc777e7c93a2";
        };
        core = {
          x86_64-linux = "990a6d7c03abfb357b36049277bd91ededa459b115cda70c80d50d74ea8009eb";
          aarch64-linux = "a72ed84d72436aa375294221419a76616eea8d16e063a05f8b55992c9079abb2";
          x86_64-darwin = "5446016dbad1ca0388a77fdfae548a9ba5ff5712a61bcc7ca19d5aec560e7610";
          aarch64-darwin = "f929554741dec095b57ad70bf64a2508bf062d3d95e289dedd28d4a75ae1d5f2";
        };
        core-ai = {
          x86_64-linux = "06ae30f9acb7d8be5d6100a0c7241929ce441274584ca0fa1dca489c467c81df";
          aarch64-linux = "32650b8d1fa666c331d86dc730c960a2864a657fcc256a566eb1a0dd8f8f2c0b";
          x86_64-darwin = "b34f700f09b15c5b30c441392cea94b507fba3f19a2cb1c15b36ba2512e0afdc";
          aarch64-darwin = "bc5e1ed77d94247a13b5f9be66dd7c32a2664efed9a4e1bc2a6481b6e3057387";
        };
        core-container = {
          x86_64-linux = "9d063b18817d37fd10717f1da4afceac20a28c2798ef1b25eb9b84415b2a517a";
          aarch64-linux = "2345c206cba424969bacacdaa198d4b952e8c3e8d412ee2c02ae46dd667f2fdb";
          x86_64-darwin = "7b1dd04870b1d8eae872bb3359bd45eff8e1a2393d1de2017337a10eb51c0094";
          aarch64-darwin = "147e25ad28e9d27ad19be512bcec8ff70c5c6d8350a52cf257a6a80b470abac8";
        };
        epic = {
          x86_64-linux = "3be4b6a821a3f2ca4ff7a16fca275e41ee574fe4f6ccca86dc88d62469c72bcd";
          aarch64-linux = "01a0280f82bfe1697c0dd154be0ed132bf599712194cfc8cfe8697b25aa17bf2";
          x86_64-darwin = "e0d1a3dfbf541c3b377a39b28b78369c433ceda0f17c9282444ffb4a0025569a";
          aarch64-darwin = "43cf5780b8f2b79eeca32523adb16d7b2c6e38548080c9ad06a9d17647ffd8a4";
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
              homepage = "https://github.com/eno-sh/enojs";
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
