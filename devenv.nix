{
  pkgs,
  lib,
  inputs,
  ...
}:

{
  packages = [
    pkgs.cargo-nextest
    pkgs.just
    # Video player for the camera's live view.
    pkgs.mpv
    # Native build dependencies for the optional desktop explorer.
    pkgs.alsa-lib
    pkgs.ffmpeg
    pkgs.nasm
    pkgs.pkg-config
    pkgs.fontconfig
    pkgs.libxcb
    pkgs.libxkbcommon
    pkgs.uv
  ];
  languages.rust = {
    enable = true;
    channel = "stable";
    version = "1.100.1";
  };

  scripts.knots.exec = ''
    exec uvx --from knots==2.0.0 knots "$@"
  '';

  tasks."code:complexity" = {
    description = "Enforce Rust code complexity thresholds";

    exec = ''
      knots -r src/ \
        --cognitive-threshold 15 \
        --mccabe-threshold 10 \
        --nesting-threshold 4 \
        --aird-threshold 85
    '';
  };

  enterShell = ''
    # GPUI and wgpu load these libraries dynamically rather than linking them.
    export LD_LIBRARY_PATH="${
      lib.makeLibraryPath [
        pkgs.wayland
        pkgs.vulkan-loader
      ]
    }''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

    skill_dir="$DEVENV_ROOT/.agents/skills/rust-best-practices"

    ${pkgs.coreutils}/bin/mkdir -p "$DEVENV_ROOT/.agents/skills"
    ${pkgs.coreutils}/bin/rm -rf -- "$skill_dir"
    ${pkgs.coreutils}/bin/cp -rL --no-preserve=mode -- \
      "${inputs.s-stack}/skills/rust-best-practices" \
      "$skill_dir"

    for skill in gpui-kit gpui-kit-design-guides; do
      skill_dir="$DEVENV_ROOT/.agents/skills/$skill"
      ${pkgs.coreutils}/bin/rm -rf -- "$skill_dir"
      ${pkgs.coreutils}/bin/cp -rL --no-preserve=mode -- \
        "${inputs.gpui-kit}/skills/$skill" "$skill_dir"
    done
  '';
}
