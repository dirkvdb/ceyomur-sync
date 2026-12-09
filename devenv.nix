{
  pkgs,
  inputs,
  ...
}:

{
  packages = [
    pkgs.cargo-nextest
    pkgs.just
    # Video player for the camera's live view.
    pkgs.mpv
    pkgs.uv
  ];
  languages.rust.enable = true;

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
    skill_dir="$DEVENV_ROOT/.agents/skills/rust-best-practices"

    ${pkgs.coreutils}/bin/mkdir -p "$DEVENV_ROOT/.agents/skills"
    ${pkgs.coreutils}/bin/rm -rf -- "$skill_dir"
    ${pkgs.coreutils}/bin/cp -rL --no-preserve=mode -- \
      "${inputs.s-stack}/skills/rust-best-practices" \
      "$skill_dir"
  '';
}
