{ config, lib, pkgs, ... }:

let
  cfg = config.services.pods;
  uuid = "pods@superwhisper.com";
  plasmoid = "com.superwhisper.pods";
  unit = "${cfg.package}/share/systemd/user/podsd.service";
in {
  options.services.pods = {
    enable = lib.mkEnableOption "the Pods AirPods user service";
    gnomeExtension.enable = lib.mkEnableOption "the Pods GNOME Shell extension";
    plasmaWidget.enable = lib.mkEnableOption "the Pods KDE Plasma widget";
    package = lib.mkOption {
      type = lib.types.package;
      default = pkgs.callPackage ./package.nix { };
      defaultText = lib.literalExpression "pkgs.callPackage ./package.nix { }";
      description = "Pods package to install.";
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ];
    # The condition wraps the whole entry: on `source` alone, an option left off leaves an entry with no source.
    xdg.dataFile."gnome-shell/extensions/${uuid}" = lib.mkIf cfg.gnomeExtension.enable {
      source = "${cfg.package}/share/gnome-shell/extensions/${uuid}";
    };
    xdg.dataFile."plasma/plasmoids/${plasmoid}" = lib.mkIf cfg.plasmaWidget.enable {
      source = "${cfg.package}/share/plasma/plasmoids/${plasmoid}";
    };
    xdg.configFile."systemd/user/podsd.service".source = unit;
    xdg.configFile."systemd/user/graphical-session.target.wants/podsd.service".source = unit;
  };
}
