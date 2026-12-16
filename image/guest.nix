{ pkgs }:

let
  miseVersion = "v2026.12.10";
  miseSha256 = "082f139671d9595461e7c26f2847b076c55b58823d539265da9aaa85a4e962ad";
  miseBinary = pkgs.fetchurl {
    url = "https://github.com/jdx/mise/releases/download/${miseVersion}/mise-${miseVersion}-linux-arm64-musl";
    sha256 = miseSha256;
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
