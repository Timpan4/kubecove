{
  pkgs ? null,
  bun2nix ? null,
  system ? builtins.currentSystem,
}:

if pkgs == null || bun2nix == null then
  let
    lock = builtins.fromJSON (builtins.readFile ./flake.lock);
    flakeCompat = lock.nodes.flake-compat.locked;
    flakeCompatSrc = builtins.fetchTarball {
      url = "https://github.com/${flakeCompat.owner}/${flakeCompat.repo}/archive/${flakeCompat.rev}.tar.gz";
      sha256 = flakeCompat.narHash;
    };
    source = builtins.path {
      path = ./.;
      name = "kubecove-source";
      filter =
        path: _type:
        let
          name = builtins.baseNameOf path;
        in
        !builtins.elem name [
          ".git"
          ".jj"
          "dist"
          "node_modules"
          "result"
          "target"
        ]
        && path != toString ./rust/gpui/build
        && builtins.match "\\.nix-.*\\.log" name == null;
    };
    compat = import flakeCompatSrc {
      src = source;
      inherit system;
    };
  in
  compat.outputs.packages.${system}
else
  let
    helm-engine = pkgs.callPackage ./nix/helm-engine.nix { };
    frontend = pkgs.callPackage ./nix/frontend.nix {
      inherit bun2nix;
    };
    # gpui 0.3 needs Rust 1.100 (stable core::mem::DropGuard); nixpkgs' default rustc is older.
    kubecove = pkgs.callPackage ./nix/kubecove.nix {
      rustPlatform = pkgs.rustPackages_1_100.rustPlatform;
      inherit helm-engine;
    };
    kubecove-check = kubecove.override { checkOnly = true; };
    web-frontend = pkgs.callPackage ./nix/frontend.nix {
      inherit bun2nix;
      runtime = "web";
    };
    kubecove-server = pkgs.callPackage ./nix/server.nix {
      frontend = web-frontend;
      inherit helm-engine;
    };
  in
  {
    inherit
      helm-engine
      frontend
      kubecove
      kubecove-check
      web-frontend
      kubecove-server
      ;
    default = kubecove;
  }
