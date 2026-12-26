{ lib, buildGoModule }:

buildGoModule {
  pname = "kubecove-helm-engine";
  version = (builtins.fromTOML (builtins.readFile ../rust/gpui/Cargo.toml)).package.version;

  src = lib.fileset.toSource {
    root = ../tools/helm-engine;
    fileset = ../tools/helm-engine;
  };
  # Changes with tools/helm-engine/go.sum.
  vendorHash = "sha256-BbiaW6J+Oa91+4HnPgNWTNY9Em9/osfUP5m0Xs5sPHg=";

  env.CGO_ENABLED = 0;
  ldflags = [ "-s" "-w" ];

  meta = {
    description = "Helm chart renderer for KubeCove without cluster access";
    homepage = "https://github.com/Timpan4/kubecove";
    license = lib.licenses.agpl3Plus;
    mainProgram = "helm-engine";
    platforms = lib.platforms.linux;
  };
}
