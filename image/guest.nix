{ pkgs }:

let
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
      mise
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
