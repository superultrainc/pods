{ lib, rustPlatform, makeWrapper, pipewire }:

let
  root = ../..;
  manifest = builtins.fromTOML (builtins.readFile (root + "/crates/daemon/Cargo.toml"));
in
rustPlatform.buildRustPackage {
  pname = "pods";
  inherit (manifest.package) version;
  src = lib.cleanSource root;
  cargoLock.lockFile = ../../Cargo.lock;
  cargoBuildFlags = [ "-p" "pods" ];

  nativeBuildInputs = [ makeWrapper ];
  buildInputs = [ pipewire ];
  # The integration tests need a writable D-Bus and PipeWire runtime and seccomp notifications.
  doCheck = false;
  doInstallCheck = true;

  postInstall = ''
    wrapProgram "$out/bin/pods" --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath [ pipewire ]}
    ln -s pods "$out/bin/pods-ctl"
    icon_dir="$out/share/icons/hicolor/scalable/status"
    extension="$out/share/gnome-shell/extensions/pods@superwhisper.com"
    install -d "$icon_dir" "$extension"
    install -m644 packaging/icons/pods-*-symbolic.svg "$icon_dir"
    install -m644 packaging/gnome-extension/pods@superwhisper.com/{extension.js,quickSettings.js,shared.js,metadata.json,stylesheet.css} "$extension"
    install -m644 packaging/icons/pods-*-symbolic.svg "$extension"
    plasmoid="$out/share/plasma/plasmoids/com.superwhisper.pods"
    install -d "$plasmoid/contents/ui" "$plasmoid/contents/config"
    install -m644 packaging/plasma-widget/com.superwhisper.pods/metadata.json "$plasmoid"
    install -m644 packaging/plasma-widget/com.superwhisper.pods/contents/ui/{*.qml,*.js} "$plasmoid/contents/ui"
    install -m644 Model.js "$plasmoid/contents/ui/Model.js"
    install -m644 packaging/plasma-widget/com.superwhisper.pods/contents/config/{main.xml,config.qml} "$plasmoid/contents/config"
    install -Dm644 -t "$out/share/licenses/pods" LICENSE packaging/third-party-licenses.txt
    install -Dm644 packaging/systemd/podsd.service "$out/share/systemd/user/podsd.service"
    substituteInPlace "$out/share/systemd/user/podsd.service" \
      --replace-fail '%h/.local/bin/pods' "$out/bin/pods"
  '';

  installCheckPhase = ''
    runHook preInstallCheck
    test "$("$out/bin/pods" --version)" = "pods ${manifest.package.version}"
    test "$(readlink "$out/bin/pods-ctl")" = pods
    ("$out/bin/pods-ctl" 2>&1 || true) | grep -F "Usage: pods-ctl <command>"
    test -f "$out/share/systemd/user/podsd.service"
    plasmoid="$out/share/plasma/plasmoids/com.superwhisper.pods"
    test -f "$plasmoid/metadata.json"
    test -f "$plasmoid/contents/ui/main.qml"
    test -f "$plasmoid/contents/ui/Model.js"
    test -f "$plasmoid/contents/ui/PodsModel.js"
    test -f "$plasmoid/contents/config/main.xml"
    for variant in buds pro max; do
      cmp "$out/share/icons/hicolor/scalable/status/pods-$variant-symbolic.svg" \
        "$out/share/gnome-shell/extensions/pods@superwhisper.com/pods-$variant-symbolic.svg"
    done
    cmp LICENSE "$out/share/licenses/pods/LICENSE"
    cmp packaging/third-party-licenses.txt "$out/share/licenses/pods/third-party-licenses.txt"
    runHook postInstallCheck
  '';

  meta = {
    description = "AirPods control and microphone capture for Linux";
    homepage = "https://github.com/superultrainc/pods";
    license = lib.licenses.mit;
    mainProgram = "pods";
    platforms = [ "x86_64-linux" "aarch64-linux" ];
  };
}
