{
  description = "Download recordings from a Ceyomur CY95 trail camera";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      cargo = (fromTOML (builtins.readFile ./Cargo.toml)).package;

      ceyomur-sync =
        {
          lib,
          stdenv,
          rustPlatform,
          installShellFiles,
          makeWrapper,
          mpv,
        }:
        rustPlatform.buildRustPackage {
          pname = cargo.name;
          inherit (cargo) version;

          src = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./src
              ./vendor/gpui-video
            ];
          };
          cargoLock.lockFile = ./Cargo.lock;

          nativeBuildInputs = [
            installShellFiles
            makeWrapper
          ];

          postInstall =
            lib.optionalString (stdenv.buildPlatform.canExecute stdenv.hostPlatform) ''
              installShellCompletion --cmd ceyomur-sync \
                --bash <($out/bin/ceyomur-sync completions bash) \
                --zsh <($out/bin/ceyomur-sync completions zsh) \
                --fish <($out/bin/ceyomur-sync completions fish)
            ''
            # `liveview` runs mpv; a player already on PATH takes precedence.
            + ''
              wrapProgram $out/bin/ceyomur-sync --suffix PATH : ${lib.makeBinPath [ mpv ]}
            '';

          meta = {
            inherit (cargo) description;
            mainProgram = "ceyomur-sync";
            platforms = lib.platforms.linux;
          };
        };
    in
    {
      packages = forAllSystems (pkgs: {
        ceyomur-sync = pkgs.callPackage ceyomur-sync { };
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.ceyomur-sync;
      });

      overlays.default = final: _prev: {
        ceyomur-sync = final.callPackage ceyomur-sync { };
      };
    };
}
