{ pkgs, sigscan }:

let
  inherit (pkgs) lib;
  tls = import ./live-tls.nix { inherit pkgs; };
  pins = lib.importJSON ../web/discord.json;
  package =
    name: pin:
    pkgs.fetchurl {
      name = "discord-${name}-${pin.version}.distro";
      inherit (pin) url sha256;
    };

  # Every locator against the two Discord builds a release is tested with on each desktop
  # platform, the pin and its `previous`.
  desktopBuilds = lib.mapAttrs (
    platform: pin:
    let
      check =
        build:
        lib.nameValuePair build.version (
          pkgs.runCommand "sunbird-locators-${platform}-${build.version}"
            {
              DISCORD_PINS = builtins.toFile "discord.json" (builtins.toJSON { distros.${platform} = build; });
              nativeBuildInputs = [
                pkgs.brotli
                pkgs.jq
                pkgs.python3
              ];
            }
            ''
              mkdir distro
              ln -s ${package platform build} distro/${build.sha256}.distro
              sh ${../scripts/check-discord.sh} ${platform} ${lib.getExe' sigscan "sigscan"} distro "$out"
            ''
        );
    in
    lib.listToAttrs (
      map check ([ (removeAttrs pin [ "previous" ]) ] ++ lib.optional (pin ? previous) pin.previous)
    )
  ) pins.distros;

  desktopLocators = lib.mapAttrs' (
    platform: builds:
    lib.nameValuePair "locators-${platform}" (
      pkgs.symlinkJoin {
        name = "sunbird-locators-${platform}";
        paths = lib.attrValues builds;
      }
    )
  ) desktopBuilds;
in
{
  inherit
    pins
    package
    tls
    desktopLocators
    desktopBuilds
    ;
}
