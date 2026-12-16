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

      pySrc = nixpkgs.lib.fileset.toSource {
        root = ./.;
        fileset = nixpkgs.lib.fileset.unions [
          ./py/sb
          ./guest
        ];
      };

      lib = {
        pyRoot = "${pySrc}/py";
        guest = {
          launcher = ./guest/launcher.sh;
          plan = ./guest/plan.sh;
          netns = ./guest/netns.sh;
          registry = ./guest/registry.sh;
          layout = ./guest/layout.sh;
          guestStatus = ./guest/guest-status.sh;
          syncGuest = ./guest/sync-guest.sh;
        };
        mkSb =
          {
            pkgs,
            sbConfig ? null,
          }:
          pkgs.writeShellApplication {
            name = "sb";
            runtimeInputs = [
              pkgs.python3
              pkgs.yq-go
              pkgs.git
            ];
            text = ''
              ${nixpkgs.lib.optionalString (
                sbConfig != null
              ) ''export SB_CONFIG_FILE="''${SB_TEST_CONFIG:-${sbConfig}}"''}
              export PYTHONPATH=${lib.pyRoot}
              exec python3 -P -m sb "$@"
            '';
          };
      };
    in
    {
      inherit lib;

      packages = forAllSystems (
        pkgs:
        rec {
          sb = lib.mkSb { inherit pkgs; };
          default = sb;
        }
        // nixpkgs.lib.optionalAttrs (pkgs.stdenv.hostPlatform.system == "aarch64-linux") {
          guest-image = import ./image/guest.nix { inherit pkgs; };
        }
      );

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShellNoCC {
          packages = with pkgs; [
            python3
            yq-go
            jq
            git
            bashInteractive
            nixfmt
          ];
        };
      });

      checks = forAllSystems (pkgs: {
        host-tests = pkgs.runCommand "sb-host-tests" {
          nativeBuildInputs = with pkgs; [
            python3
            bashInteractive
            jq
            yq-go
            git
          ];
        } ''
          cp -r ${./py} py
          cp -r ${./guest} guest
          chmod -R u+w py guest
          cd py
          python3 -m unittest discover -v
          touch "$out"
        '';
      });
    };
}
