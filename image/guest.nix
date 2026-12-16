{ pkgs }:

let
  miseVersion = "2026.11.6";
  miseBinary = pkgs.fetchurl {
    url = "https://github.com/jdx/mise/releases/download/v${miseVersion}/mise-v${miseVersion}-linux-arm64-musl";
    hash = "sha256-Zc4v+OIbuE8RGxhAZyQMgz9GnhjGNRxbz11MQian+t8=";
  };
  guestMise = pkgs.runCommand "guest-mise-${miseVersion}" { } ''
    install -Dm755 ${miseBinary} "$out/bin/mise"
  '';

  tools = pkgs.buildEnv {
    name = "sb-guest-tools";
    paths = with pkgs; [
      bashInteractive
      coreutils
      findutils
      gawk
      gnugrep
      gnused
      jq
      gitMinimal
      guestMise
      bubblewrap
      iproute2
      iptables
      util-linuxMinimal.bin
    ];
    pathsToLink = [
      "/bin"
      "/sbin"
    ];
  };
in
pkgs.dockerTools.buildLayeredImage {
  name = "sb-guest";
  compressor = "none";
  contents = with pkgs.dockerTools; [
    tools
    binSh
    usrBinEnv
    fakeNss
    caCertificates
  ];
  extraCommands = ''
    mkdir -p root tmp run var dev
    chmod 1777 tmp
  '';
  config.Labels."org.opencontainers.image.source" = "https://github.com/shelken/agent-sandbox";
  config.Env = [
    "PATH=/bin:/sbin:/usr/bin"
    "HOME=/root"
  ];
}
