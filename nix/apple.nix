{
  pkgs,
  fenix,
  crane,
}:

let
  inherit (pkgs) lib;

  # The Mac builders hold this Xcode in their store (dotfiles' modules/darwin/xcode.nix, same
  # hash) and advertise the "xcode" system feature. Dropping the string context keeps Xcode out of
  # the checks' inputs, so CI never copies its 9 GB into the cache.
  xcode = builtins.unsafeDiscardStringContext "${pkgs.requireFile {
    name = "Xcode.app";
    hashMode = "recursive";
    hash = "sha256-UBDey19uBljjRw84bY4rzxetFEkHiXLEj39Q578jYL8=";
    message = "Add Xcode to the store with: nix store add --name Xcode.app ./Xcode.app";
  }}";
  developerDir = "${xcode}/Contents/Developer";
  xcodeToolchain = "${developerDir}/Toolchains/XcodeDefault.xctoolchain";

  toolchain =
    with fenix;
    combine [
      stable.cargo
      stable.clippy
      stable.rustc
      targets.x86_64-apple-darwin.stable.rust-std
    ];

  craneLib = ((crane.mkLib pkgs).overrideToolchain (_: toolchain)).overrideScope (
    _: _: {
      # Use the builder's pinned Xcode.
      stdenvSelector = p: p.stdenvNoCC;
    }
  );

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../crates
      ../wit
    ];
  };

  cargoVendorDir = craneLib.vendorCargoDeps { inherit src; };

  common = {
    inherit src cargoVendorDir;
    pname = "phoenix-apple";
    version = (lib.importTOML ../Cargo.toml).workspace.package.version;
    strictDeps = true;
    requiredSystemFeatures = [ "xcode" ];
    # Panic locations carry each crate's source path, so the dylibs kept the vendor dir as a
    # runtime reference that the cache refuses to sign.
    RUSTFLAGS = "--remap-path-prefix=${cargoVendorDir}=/vendor";
    # /usr/bin's cc, ld and xcrun are shims that follow DEVELOPER_DIR into the store's Xcode and
    # pick each target's SDK, which Xcode's own clang leaves to the caller.
    __noChroot = true;
    preConfigure = ''
      export DEVELOPER_DIR=${developerDir}
      export LIBCLANG_PATH=${xcodeToolchain}/usr/lib
      unset SDKROOT
      mkdir -p "$NIX_BUILD_TOP/xcode-bin"
      for tool in ar c++ cc clang clang++ codesign ld lipo ranlib strip xcrun; do
        ln -sf "/usr/bin/$tool" "$NIX_BUILD_TOP/xcode-bin/$tool"
      done
      export PATH="$NIX_BUILD_TOP/xcode-bin:$PATH"
    '';
  };

  members = import ./members.nix { inherit lib; };
  check =
    {
      name,
      roots,
      profile,
      cargoExtraArgs,
      buildPhaseCargoCommand,
      env ? { },
      tests ? false,
      # Keep the loader for live checks.
      loader ? null,
      # The program under target/ to keep.
      bin ? null,
    }:
    let
      args = common // {
        inherit cargoExtraArgs;
        CARGO_PROFILE = profile;
        # Builds the dependencies' test targets too, so `cargo test` finds them cached.
        doCheck = tests;
        # Set deployment targets after stdenv has applied its defaults.
        preConfigure =
          common.preConfigure
          + lib.concatStrings (lib.mapAttrsToList (name: value: "export ${name}=${value}\n") env);
      };
    in
    craneLib.mkCargoDerivation (
      args
      # Clippy's dependency builds don't match `cargo check`'s, so the cached deps come from it.
      // members.cached craneLib (args // { cargoCheckCommand = "cargoWithProfile clippy"; }) {
        inherit roots;
        config = false;
      }
      // {
        pname = "phoenix-${name}";
        inherit buildPhaseCargoCommand;
        doInstallCargoArtifacts = false;
        installPhaseCommand =
          "mkdir -p $out\n"
          + lib.optionalString (bin != null) "install -Dm755 target/${bin} $out/bin/${baseNameOf bin}\n"
          + lib.optionalString (loader != null) "install -Dm644 target/${loader} $out/lib/${baseNameOf loader}\n";
      }
    );
in
{
  inherit check;
}
