{
  description = "WikiGems development tools and encrypted settings";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    sops-nix.url = "github:Mic92/sops-nix";
    sops-nix.inputs.nixpkgs.follows = "nixpkgs";
    git-hooks.url = "github:cachix/git-hooks.nix";
    git-hooks.inputs.nixpkgs.follows = "nixpkgs";
    sbf = {
      url = "tarball+https://static.crates.io/crates/cargo-build-sbf/cargo-build-sbf-4.6.0.crate";
      flake = false;
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      sops-nix,
      git-hooks,
      sbf,
      ...
    }:
    let
      eachSystem = nixpkgs.lib.genAttrs [
        "aarch64-darwin"
        "x86_64-linux"
        "aarch64-linux"
      ];
      mkHooks =
        {
          system,
          pkgs,
          includeLocalHooks ? true,
        }:
        git-hooks.lib.${system}.run {
          src = self;
          hooks = {
            nixfmt.enable = true;

            oxfmt = {
              enable = true;
              package = pkgs.oxfmt;
            };

            oxlint = {
              enable = true;
              package = pkgs.oxlint;
              entry = "${pkgs.oxlint}/bin/oxlint --deny-warnings";
            };

            tsc = {
              enable = includeLocalHooks;
              name = "tsc";
              entry = "${pkgs.go-task}/bin/task typecheck";
              files = "\\.tsx?$";
              pass_filenames = false;
            };

            vitest-related = {
              enable = includeLocalHooks;
              name = "vitest (related)";
              entry = "${pkgs.bun}/bin/bun --bun vitest related --run --passWithNoTests";
              files = "\\.tsx?$";
            };

            protect-main = {
              enable = includeLocalHooks;
              name = "protect main";
              entry = "./scripts/hooks/protect-main.sh";
              stages = [ "pre-push" ];
              pass_filenames = false;
            };

            pre-push-check = {
              enable = includeLocalHooks;
              name = "pre-push check";
              entry = toString (
                pkgs.writeShellScript "wikigems-pre-push" ''
                  set -euo pipefail
                  ${pkgs.oxfmt}/bin/oxfmt --check
                  ${pkgs.oxlint}/bin/oxlint --deny-warnings
                  ${pkgs.go-task}/bin/task typecheck
                  ${pkgs.go-task}/bin/task check:workspaces
                  ${pkgs.go-task}/bin/task test
                ''
              );
              stages = [ "pre-push" ];
              pass_filenames = false;
            };

            post-merge-prune = {
              enable = includeLocalHooks;
              name = "prune merged branches";
              entry = toString (
                pkgs.writeShellScript "wikigems-post-merge" ''
                  set -euo pipefail
                  branch="$(${pkgs.git}/bin/git symbolic-ref --quiet --short HEAD || true)"
                  if [ "$branch" = "main" ]; then
                    ${pkgs.bun}/bin/bun scripts/git-prune.ts --no-fetch
                  fi
                ''
              );
              stages = [ "post-merge" ];
              pass_filenames = false;
            };
          };
        };
    in
    {
      checks = eachSystem (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          pre-commit-check = mkHooks {
            inherit system pkgs;
            includeLocalHooks = false;
          };
        }
      );

      packages = eachSystem (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          platform-tools = pkgs.callPackage ./nix/platform-tools.nix { };
          ci = pkgs.buildEnv {
            name = "wikigems-ci";
            paths = with pkgs; [
              bun
              nodejs_24
              git
              go-task
              oxfmt
              oxlint
              typescript_7
              gitleaks
            ];
            pathsToLink = [ "/bin" ];
          };
          cargo-build-sbf =
            let
              tools = self.packages.${system};
              sdk = "${tools.platform-tools}/v${tools.platform-tools.version}/platform-tools";
            in
            pkgs.writeShellScriptBin "cargo-build-sbf" ''
              if [ "$1" = build-sbf ]; then shift; fi
              export SOLANA_PLATFORM_TOOLS_DIR="${tools.platform-tools}"
              export PATH="${sdk}/rust/bin:$PATH"
              unset RUSTC CARGO
              exec ${tools.sbf-cli}/bin/cargo-build-sbf --no-rustup-override --skip-tools-install "$@"
            '';
          sbf-cli = pkgs.rustPlatform.buildRustPackage {
            pname = "cargo-build-sbf";
            version = "4.6.0";
            src = sbf;
            cargoLock.lockFile = "${sbf}/Cargo.lock";
            nativeBuildInputs = [ pkgs.pkg-config ];
            buildInputs = [ pkgs.openssl ];
            # The upstream integration tests download the Solana toolchain.
            doCheck = false;
          };
        }
      );
      devShells = eachSystem (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          tools = self.packages.${system};
          devHooks = mkHooks {
            inherit system pkgs;
            includeLocalHooks = true;
          };
          simulationTools = with pkgs; [
            tools.ci
            rustc
            cargo
            rustfmt
            clippy
            pkg-config
            openssl
            tools.cargo-build-sbf
          ];
          chrome = pkgs.playwright-driver.components.chromium;
          executable =
            {
              aarch64-darwin = "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing";
              x86_64-linux = "chrome-linux64/chrome";
              aarch64-linux = "chrome-linux-arm64/chrome";
            }
            .${system};
        in
        {
          simulation = pkgs.mkShell { packages = simulationTools; };
          default = pkgs.mkShell {
            packages =
              simulationTools
              ++ devHooks.enabledPackages
              ++ (with pkgs; [
                wrangler
                turso-cli
                envchain
                age
                sops
                solana-cli
                anchor
              ]);
            shellHook = devHooks.shellHook;
            WIKIGEMS_WRANGLER = "${pkgs.wrangler}/bin/wrangler";
            CHROME_PATH = "${chrome}/${executable}";
          };
        }
      );
      nixosModules.default.imports = [
        sops-nix.nixosModules.sops
        ./nix/secrets.nix
      ];
      darwinModules.default.imports = [
        sops-nix.darwinModules.sops
        ./nix/secrets.nix
      ];
    };
}
