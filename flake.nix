{
  description = "Eno.js Go binary for Linux";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/23bf3288d87fd6d46b0f2ef6e7050b770839f5d6";

  outputs = { self, nixpkgs }:
    let
      releases = {
        x86_64-linux = {
          url = "https://github.com/eno-sh/enojs/releases/download/v0.1.0/eno-0.1.0-go-linux-x86_64.tar.gz";
          sha256 = "18677a87e58f66e73f53b461e8ef1173c01409e8085b73382b688101ff93419d";
        };
        aarch64-linux = {
          url = "https://github.com/eno-sh/enojs/releases/download/v0.1.0/eno-0.1.0-go-linux-aarch64.tar.gz";
          sha256 = "eecdba30a62e90e59bb58d61ba8e98ff5003a3e7389e8de842a08828829a2bd2";
        };
      };
    in {
      packages = builtins.mapAttrs (system: source:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          eno = pkgs.stdenv.mkDerivation {
            pname = "eno-go";
            version = "0.1.0";
            src = pkgs.fetchurl source;
            sourceRoot = ".";
            nativeBuildInputs = [ pkgs.autoPatchelfHook ];
            buildInputs = [ pkgs.stdenv.cc.cc.lib pkgs.openssl pkgs.zlib pkgs.zstd ];
            dontBuild = true;
            dontStrip = true;
            installPhase = ''
              runHook preInstall
              install -Dm755 eno "$out/bin/eno"
              cp -a lib "$out/lib"
              install -Dm644 LICENSE "$out/share/licenses/eno/LICENSE"
              runHook postInstall
            '';
            doInstallCheck = true;
            installCheckPhase = ''
              "$out/bin/eno" --version | grep -F "0.1.0"
              echo 'const x: number = 42; console.log(x);' > hello.ts
              "$out/bin/eno" run hello.ts | grep -Fx 42
            '';
            meta = {
              description = "Eno.js Go runtime, prebuilt Linux edition";
              homepage = "https://github.com/eno-sh/enojs";
              mainProgram = "eno";
              platforms = builtins.attrNames releases;
            };
          };
        in { inherit eno; default = eno; }
      ) releases;
    };
}
