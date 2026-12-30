{
  description = "Venix desktop runtime and plugin development tools";

  inputs = {
    nixpkgs.url = "https://channels.nixos.org/nixpkgs-unstable/nixexprs.tar.zst";
    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    crane.url = "github:ipetkov/crane";
    microcord = {
      url = "github:microcord/server";
      flake = false;
    };
    plugins = {
      url = "github:sunbird-tools/plugins";
      flake = false;
    };
  };

  outputs =
    {
      nixpkgs,
      fenix,
      crane,
      microcord,
      plugins,
      ...
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
    in
    {
      packages = forAllSystems (
        system:
        import ./nix/packages.nix {
          pkgs = nixpkgs.legacyPackages.${system};
          fenix = fenix.packages.${system};
        }
      );

      devShells = forAllSystems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          toolchain =
            with fenix.packages.${system};
            combine [
              latest.cargo
              latest.clippy
              latest.rust-src
              latest.rustc
              latest.rustfmt
              targets.wasm32-unknown-unknown.latest.rust-std
            ];
        in
        {
          default = pkgs.mkShell {
            packages = [
              toolchain
              pkgs.binaryen
              pkgs.esbuild
              pkgs.llvmPackages.clang
              pkgs.nushell
              pkgs.rust-analyzer
              pkgs.typescript
            ];

            LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";
          };
        }
      );

      checks.x86_64-linux = import ./nix/checks.nix {
        pkgs = import nixpkgs {
          system = "x86_64-linux";
          config.allowUnfree = true;
        };
        inherit crane microcord;
        fenix = fenix.packages.x86_64-linux;
        pluginsRepo = plugins;
      };

      checks.aarch64-linux = {
        inherit
          (import ./nix/checks.nix {
            pkgs = nixpkgs.legacyPackages.aarch64-linux;
            inherit crane microcord;
            fenix = fenix.packages.aarch64-linux;
            pluginsRepo = plugins;
          })
          clippy-host
          test
          ;
      };

      checks.aarch64-darwin = import ./nix/darwin-checks.nix {
        pkgs = import nixpkgs {
          system = "aarch64-darwin";
          config.allowUnfreePredicate = pkg: nixpkgs.lib.getName pkg == "Xcode.app";
        };
        fenix = fenix.packages.aarch64-darwin;
        inherit crane microcord;
        inherit
          (import ./nix/packages.nix {
            pkgs = nixpkgs.legacyPackages.x86_64-linux;
            fenix = fenix.packages.x86_64-linux;
          })
          plugins
          ;
      };

      formatter = forAllSystems (system: nixpkgs.legacyPackages.${system}.nixfmt);
    };
}
