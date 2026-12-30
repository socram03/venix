{
  pkgs,
  fenix,
  crane,
  microcord,
  plugins,
}:

let
  inherit (pkgs) lib;
  apple = import ./apple.nix { inherit pkgs fenix crane; };
  members = import ./members.nix { inherit lib; };
  macos = [
    "phoenix-hook"
    "phoenix-sigs"
    "phoenix-runtime"
    "phoenix-runtime-desktop"
    "phoenix-ui-desktop"
    "phoenix-loader"
  ];
  pin = (lib.importJSON ../web/discord.json).distros.macos-aarch64;
  harness = apple.check {
    name = "macos-harness";
    roots = [ "plugin-harness" ];
    profile = "release";
    cargoExtraArgs = "--locked -p plugin-harness";
    bin = "release/plugin-harness";
    buildPhaseCargoCommand = "cargoWithProfile build $cargoExtraArgs";
  };
in
lib.fix (self: {
  live-macos-aarch64 = import ./live-macos.nix {
    inherit pkgs harness plugins;
    backend = import ./microcord.nix { inherit pkgs microcord; };
    inherit (pin) version;
    loader = self.macos;
    tls = import ./live-tls.nix { inherit pkgs; };
    distro = pkgs.fetchurl {
      name = "discord-macos-aarch64-${pin.version}.distro";
      inherit (pin) url sha256;
    };
  };

  macos = apple.check {
    name = "macos";
    roots = macos ++ [ "sigscan" ];
    profile = "dev-fast";
    tests = true;
    cargoExtraArgs = "--locked ${members.flags macos}";
    loader = "dev-fast/libphoenix.dylib";
    buildPhaseCargoCommand = ''
      cargoWithProfile clippy $cargoExtraArgs -p sigscan --no-deps -- -D warnings
      cargoWithProfile test $cargoExtraArgs
      cargoWithProfile build --locked -p phoenix-loader
    '';
  };

  macos-x86_64-loader = apple.check {
    name = "macos-x86_64-loader";
    roots = [ "phoenix-loader" ];
    profile = "release";
    cargoExtraArgs = "--locked --target x86_64-apple-darwin -p phoenix-loader";
    loader = "x86_64-apple-darwin/release/libphoenix.dylib";
    env.MACOSX_DEPLOYMENT_TARGET = "13.0";
    buildPhaseCargoCommand = "cargoWithProfile build $cargoExtraArgs";
  };
})
