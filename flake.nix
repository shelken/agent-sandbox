{
  description = "Microsandbox-based agent sandbox CLI (sb) and guest isolation runtime";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixpkgs-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "aarch64-darwin"
        "x86_64-darwin"
        "aarch64-linux"
        "x86_64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});

      sbSrc = nixpkgs.lib.fileset.toSource {
        root = ./.;
        fileset = nixpkgs.lib.fileset.unions [
          ./Cargo.toml
          ./Cargo.lock
          ./src
          ./tests
          ./guest
        ];
      };

      lib = {
        mkSb =
          { pkgs }:
          pkgs.rustPlatform.buildRustPackage {
            pname = "sb";
            version = "0.1.0";
            src = sbSrc;
            cargoLock.lockFile = ./Cargo.lock;

            nativeBuildInputs = [ pkgs.makeWrapper ];
            nativeCheckInputs = [
              pkgs.bashInteractive
              pkgs.jq
              pkgs.git
            ];

            postInstall = ''
              wrapProgram $out/bin/sb --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.git ]}
            '';
          };
      };
    in
    {
      inherit lib;

      packages = forAllSystems (pkgs: rec {
        sb = lib.mkSb { inherit pkgs; };
        default = sb;
      });

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShellNoCC {
          packages = with pkgs; [
            jq
            git
            bashInteractive
            nixfmt
          ];
        };
      });

      checks = forAllSystems (pkgs: {
        host-tests = self.packages.${pkgs.stdenv.hostPlatform.system}.sb;
      });
    };
}
