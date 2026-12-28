# SPDX-License-Identifier: FSL-1.1-Apache-2.0
{
  description = "AppRafter platform development environment";

  inputs = {
    # A RELEASE branch, not nixos-unstable. Unstable already carries
    # kubernetes-helm 4.x and nixpkgs has no `kubernetes-helm_3` fallback, so on
    # unstable a routine `nix flake update` would swap the dev shell's helm
    # major — a toolchain change arriving as a side effect of a lockfile
    # refresh, with nothing naming it. The release branch still moves (it is
    # a branch, and flake.lock pins the rev), it just does not cross majors
    # underneath us.
    #
    # HELM 3 HERE, HELM 4 IN CI — ON PURPOSE. Every workflow that installs
    # helm pins 4.3.0 (scripts/upstream-pins.json `tool-helm`), while this
    # shell and the dev container that mirrors it (`devcontainer-helm`) run
    # this branch's helm 3, 3.20. `apprafter` runs whatever helm the user has
    # installed, users have either major, and the two apply a release
    # differently: helm 4 installs server-side, which is why re-running
    # cluster-bootstrap after a loader change conflicts with Argo CD there
    # (WI-369). The CLI has to work under both, and with CI on 4 this
    # tool-belt is where helm 3 still gets run. Two facts bound the split:
    # 3.20 receives no patches (the last was 3.20.2, 2026-04-09; helm 3 went on
    # to 3.22), and helm 3 as a whole gets security fixes only until
    # 2026-11-11. Move the shell and the dev container to helm 4 together
    # before then: the next release branch (nixos-26.11) will carry helm 4,
    # and if it is not out in time, pin a helm release binary here the way
    # `cuePinned` pins cue.
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";
    # Desktop-only pin (WI-636): the desktop app links the SAME system stack
    # (glibc, GTK, PAM) that the host's login/auth stack runs. This input is
    # pinned to the revision this machine's NixOS 26.11 (26.11.20261020.
    # 02c087f) runs — chosen because it matches THIS host, not because exact
    # revision equality were a rule: what an app actually needs is compatible
    # symbol versions, and scripts/check-desktop-linux-runtime.py checks the
    # built binary's real runtime against that. The CLI input above
    # (nixos-26.05, glibc 2.42) stays the default shell's world; a desktop
    # process mixing the two glibcs is the startup ABI crash WI-635
    # diagnosed (host pam_unix 1.7.2 needs GLIBC_2.43 + transitive libcrypt).
    # Consumed ONLY by desktopShell; nothing else may use it. The lock entry
    # is generated (`nix flake lock --update-input nixpkgs-desktop`).
    nixpkgs-desktop.url = "github:NixOS/nixpkgs/02c087f3fe673c9e317f206a627cb6b910336dbe";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs =
    {
      nixpkgs,
      nixpkgs-desktop,
      flake-utils,
      ...
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = nixpkgs.legacyPackages.${system};

        # restic comes from nixpkgs (0.18.1 on nixos-26.05), unlike cue: the
        # CLI's local backup verbs run it against the same repositories the
        # in-cluster runner writes, so what matters is that both are on one
        # MINOR, and the runner's Dockerfile already asserts that minor at
        # build time (`ARG RESTIC_MINOR=`). It is read from there, not written
        # a second time, and the dev shell warns when a lock update moves
        # nixpkgs' restic to another minor.
        resticMinor =
          let
            prefix = "ARG RESTIC_MINOR=";
            lines = pkgs.lib.splitString "\n" (builtins.readFile ./cli/apprafter-backup/Dockerfile);
            arg = pkgs.lib.findFirst (pkgs.lib.hasPrefix prefix) null lines;
          in
          if arg == null then null else pkgs.lib.removePrefix prefix arg;
        resticWarning =
          if resticMinor == null then
            "flake.nix: no `ARG RESTIC_MINOR=` in cli/apprafter-backup/Dockerfile, so the dev shell's restic ${pkgs.restic.version} is checked against nothing."
          else if pkgs.lib.versions.majorMinor pkgs.restic.version != resticMinor then
            "flake.nix: nixpkgs ships restic ${pkgs.restic.version}, but the backup runner asserts ${resticMinor}.x (cli/apprafter-backup/Dockerfile RESTIC_MINOR): the CLI and the runner would work one repository with different restic minors."
          else
            null;

        # CUE is pinned to the SAME version every other place in this repo pins
        # it — the setup-cue inputs in .github/workflows, the CMP sidecar's
        # Dockerfile ARG, and .devcontainer/post-create.sh.
        #
        # It is taken from the upstream release rather than from nixpkgs on
        # purpose. `scripts/crd-check.sh` says it runs under `nix develop` so
        # that cue is "the flake.lock-pinned version: ONE cue version across
        # local and CI" — and until 2026-09 that claim was simply false. The
        # flake gave whatever nixpkgs happened to carry (0.16.1) while CI's
        # setup-cue installed 0.10.0, six minors apart, and the byte-identity
        # gate that sentence exists to justify was comparing output from two
        # different evaluators. Fetching the release binary is what makes the
        # claim true, and it costs one hash instead of a Go rebuild.
        #
        # Bumping cue means editing THIS version and hash together with the
        # workflow inputs, the Dockerfile ARG and the devcontainer script. The
        # hash is the sha256 of the release tarball:
        #   nix-prefetch-url --type sha256 \
        #     https://github.com/cue-lang/cue/releases/download/vX.Y.Z/cue_vX.Y.Z_linux_amd64.tar.gz
        # Written WITH the leading "v" so it is byte-identical to the string
        # every other cue pin in this repo carries — the version watcher
        # compares the captured strings literally and reports a mismatch as
        # drift, which is the right behaviour and which a bare "0.17.1" here
        # would trip on every run.
        cueVersion = "v0.17.1";
        cuePinned = pkgs.stdenv.mkDerivation {
          pname = "cue";
          version = pkgs.lib.removePrefix "v" cueVersion;
          src = pkgs.fetchurl {
            url = "https://github.com/cue-lang/cue/releases/download/${cueVersion}/cue_${cueVersion}_${
              if pkgs.stdenv.hostPlatform.isDarwin then "darwin" else "linux"
            }_${if pkgs.stdenv.hostPlatform.isAarch64 then "arm64" else "amd64"}.tar.gz";
            sha256 =
              {
                "x86_64-linux" = "sha256-o5sMl2lQadldJ22Zvg9dursIHYAb/cm6Sbdu+vlOI2k=";
              }
              .${system} or (throw "flake.nix: no cue ${cueVersion} hash recorded for ${system} — add one beside the x86_64-linux entry");
          };
          sourceRoot = ".";
          # A single static binary; there is nothing to build or patch.
          dontBuild = true;
          dontConfigure = true;
          installPhase = "install -Dm755 cue $out/bin/cue";
        };

        # kind is pinned to the SAME version every workflow and e2e/lib.sh pair
        # with APPRAFTER_KIND_NODE_IMAGE (scripts/upstream-pins.json `tool-kind`).
        # nixpkgs (nixos-26.05) carries kind 0.31.0, which cannot load images
        # into a v1.36 node (containerd config version 4). Fetching the release
        # binary keeps local `nix develop` walks aligned with CI.
        kindVersion = "v0.33.0";
        kindPinned = pkgs.stdenv.mkDerivation {
          pname = "kind";
          version = pkgs.lib.removePrefix "v" kindVersion;
          src = pkgs.fetchurl {
            url = "https://kind.sigs.k8s.io/dl/${kindVersion}/kind-${
              if pkgs.stdenv.hostPlatform.isDarwin then "darwin" else "linux"
            }-${if pkgs.stdenv.hostPlatform.isAarch64 then "arm64" else "amd64"}";
            sha256 =
              {
                "x86_64-linux" = "sha256-ruYVFWFCJ1a3ZKSuKOf0TNpa9anurTzJmFESsd6Njg0=";
              }
              .${system} or (throw "flake.nix: no kind ${kindVersion} hash recorded for ${system} — add one beside the x86_64-linux entry");
          };
          dontUnpack = true;
          dontBuild = true;
          dontConfigure = true;
          installPhase = "install -Dm755 $src $out/bin/kind";
        };

        # Expected Rust minor read straight from cli/rust-toolchain.toml so the
        # dev shell warns instead of silently drifting if the pin moves.
        rustChannel =
          let
            lines = pkgs.lib.splitString "\n" (builtins.readFile ./cli/rust-toolchain.toml);
            match = pkgs.lib.findFirst (l: builtins.match "^channel[[:space:]]*=[[:space:]]*\"([^\"]+)\".*" l != null) null lines;
          in
          if match == null then null else builtins.head (builtins.match "^channel[[:space:]]*=[[:space:]]*\"([^\"]+)\".*" match);

        # Desktop-only nixpkgs (see the `nixpkgs-desktop` input above). Used
        # ONLY by desktopShell: the default shell, cuePinned, restic and every
        # other pin below keep `pkgs` (nixos-26.05) untouched.
        desktopPkgs = nixpkgs-desktop.legacyPackages.${system};

        # tauri-driver (WI-829): gone from nixpkgs — removed alongside
        # webkitgtk 4.0/libsoup 2.4 (cargo-tauri_1's removal throw), so
        # NEITHER locked pin carries it and it cannot be taken from `packages`
        # the way xvfb-run is. Tauri's WebDriver tests still need it: it
        # speaks WebDriver to WebKitWebDriver (in this shell via
        # webkitgtk_4_1) with the Tauri-specific options e2e tooling passes.
        # Built from the crates.io release INSIDE the existing desktop pin's
        # toolchain (desktopPkgs.rustPlatform — the same 26.11 world that
        # builds the app), no new nixpkgs input. 2.1.0 is the latest stable
        # (the 3.0 line is alpha; rust-version 1.90 sits under this pin's
        # rustc); the fetchCrate hash verifies the fetched artifact and
        # cargoHash pins the vendored dependency closure from that source's
        # Cargo.lock. Consumed ONLY by desktopShell, like desktopPkgs itself.
        tauriDriver = desktopPkgs.rustPlatform.buildRustPackage {
          pname = "tauri-driver";
          version = "2.1.0";
          src = desktopPkgs.fetchCrate {
            pname = "tauri-driver";
            version = "2.1.0";
            # TWO hashes describe the SAME pinned 2.1.0 artifact. crates.io's
            # published cksum for the .crate FILE is
            # 2f2e29bd…b0c1953 (hex) = sha256-Ly4pvWkA+3GN/cBvLno3HWCHwIXar4NwmEfvPmsMGVM=
            # — independently confirmed by curl download + sha256sum and by
            # crates.io's registry index. But fetchCrate at this pin defaults
            # to unpack=true (it is a fetchzip), so its `hash` verifies the
            # UNPACKED tree, which is sha256-Ttik3t/IUnze3SHcpH9zPS1UwW9B/V70Wvel+eBHhOE=
            # — recorded from the sandbox fetch and reproducible.
            hash = "sha256-Ttik3t/IUnze3SHcpH9zPS1UwW9B/V70Wvel+eBHhOE=";
          };
          # Vendored dependency closure of the source's Cargo.lock (WI-829),
          # discovered from the fixed-output vendor fetch. The intentional
          # fakeHash discovery failure was recorded once.
          cargoHash = "sha256-x7cz2KLNLJRlPqahV/BwyYJcncfUyhIp6/gORhvudZI=";
        };

        # AppRafter Desktop (ADR 0067). A SEPARATE shell so the default one does not
        # pull a WebKitGTK/GTK closure. x86_64-linux only — macOS/Windows desktop work
        # uses rustup + bun (design spec §6.1). The Tauri CLI comes from desktop/bun.lock
        # (`bun run tauri`), NOT nixpkgs' cargo-tauri (one minor behind): tauri-cli
        # refuses a build whose crate and @tauri-apps/api minors disagree. Rust comes
        # from rustup (desktop/rust-toolchain.toml), which nixpkgs' rustc would ignore.
        # bun comes from mise (mise.toml pins 1.4) or the user's own install, the same
        # way: nixpkgs' bun is 1.3 at the locked rev and cannot read desktop/bun.lock
        # (lockfileVersion 2, written by bun 1.4). The shellHook warns, never fails,
        # when the bun on PATH is not 1.4.x.
        #
        # The GTK/PAM library graph comes from desktopPkgs (the host's
        # 26.11 world, glibc 2.44) — NEVER from `pkgs`, and the ambient
        # LD_LIBRARY_PATH is NOT appended to (see the shellHook). The small
        # CLI leaf tools in `packages` stay on the old pin: cue is a static
        # upstream binary and just/jq/git/xvfb-run are not part of the GUI
        # library graph, so no GTK/PAM from the old pkgs reaches the app's
        # process. That is a statement about this graph, not about process
        # inheritance in general — anything spawned with this shell's
        # environment inherits its (coherent) LD path by design.
        desktopShell = desktopPkgs.mkShell {
          name = "apprafter-desktop";
          # Build tooling from the SAME nixpkgs as the libraries it wraps, or
          # pkg-config lookups and wrapGAppsHook's schema/install-file handling
          # would mix 26.05 and 26.11 paths inside one build.
          nativeBuildInputs = with desktopPkgs; [ pkg-config wrapGAppsHook3 ];
          # linux-pam: desktop/os-auth's PAM fallback links -lpam (nonstick's libpam-sys).
          # No appindicator: the app has no tray yet, and nothing in its graph links or loads
          # one (`cargo tree -i libappindicator` prints nothing); it returns with the tray.
          buildInputs = with desktopPkgs; [
            webkitgtk_4_1 gtk3 libsoup_3 librsvg glib-networking
            gsettings-desktop-schemas dbus linux-pam
          ];
          packages = with pkgs; [
            cuePinned just jq git xvfb-run tauriDriver
            # kubectl (WI-835): native Core drives its unmodified kubectl
            # subprocess path against the owned loopback fixture from THIS
            # shell. Same nixos-26.05 kubectl as the default shell — a leaf
            # tool on the old pin, per the policy above, never a runtime
            # dependency of the app.
            kubectl
            # openssl (WI-855): test-only CLI that issues the self-signed
            # certificate for the owned loopback HTTPS fixture (WI-854); the
            # app never runs it. From the existing locked desktop input
            # (desktopPkgs) — no new input, no lockfile change.
            desktopPkgs.openssl
          ];
          # Rust >= 1.90 links x86_64-linux-gnu with its bundled rust-lld;
          # pointing cargo at THIS shell's cc gives the binary the desktop
          # glibc's loader/PT_INTERP (verified on the actual build). It does
          # NOT by itself produce GTK RUNPATHs — the observed build has a
          # correct interpreter but no GTK RUNPATH — so launch the app from
          # THIS shell (its LD_LIBRARY_PATH) and verify it with
          # scripts/check-desktop-linux-runtime.py
          # --library-path="$LD_LIBRARY_PATH" before starting it.
          CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER = "${desktopPkgs.stdenv.cc}/bin/cc";
          shellHook = ''
            # GTK file chooser and HiDPI scale need the schemas (NixOS wiki, Tauri).
            export XDG_DATA_DIRS="$GSETTINGS_SCHEMAS_PATH''${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
            export GIO_MODULE_DIR="${desktopPkgs.glib-networking}/lib/gio/modules/"
            # Every library the app loads, from THIS shell's closure ONLY.
            # Deliberately NOT extended with the ambient LD_LIBRARY_PATH: a
            # NixOS user profile can carry a foreign gnutls built against a
            # different glibc, and glib-networking's GIO TLS module would load
            # it and crash the app at startup (the WI-635 failure). glib-networking
            # and its gnutls provider are therefore listed explicitly so the
            # coherent 26.11 build wins outright. (atk ships inside
            # at-spi2-core.) linux-pam: every desktop/os-auth binary links libpam.
            export LD_LIBRARY_PATH="${
              desktopPkgs.lib.makeLibraryPath (
                with desktopPkgs;
                [
                  webkitgtk_4_1 gtk3 libsoup_3 glib glib-networking gnutls cairo
                  pango gdk-pixbuf harfbuzz at-spi2-core librsvg dbus linux-pam
                ]
              )
            }"
            case "$(bun --version 2>/dev/null)" in
              1.4.*) ;;
              *) echo "apprafter-desktop: desktop/bun.lock needs bun 1.4.x, found '$(bun --version 2>/dev/null || echo none)' — install it with mise (mise.toml) or from bun.sh" >&2 ;;
            esac
          '';
        };
      in
      {
        devShells = {
          default = pkgs.lib.warnIf (resticWarning != null) resticWarning (pkgs.mkShell ({
            name = "apprafter";

            packages = with pkgs; [
              # Configuration language — the version pinned above, NOT nixpkgs'.
              # See the `cuePinned` comment for why.
              cuePinned

              # Argo CD ships custom resource health as Lua in `argocd-cm`, and a
              # broken script fails SILENTLY — Argo logs it and falls back. This
              # is what `scripts/check-argocd-health-lua.sh` runs them under.
              lua

              # Rust comes from rustup via {cli,operator,desktop}/rust-toolchain.toml
              # (matching desktopShell and scripts/upstream-pins.json
              # `rust-toolchain-minor`). nixpkgs' older Rust (1.95 on nixos-26.05)
              # is deliberately NOT included here because it would shadow rustup
              # and ignore the per-workspace pin.

              # Dependency health, which the version watcher cannot see: an
              # abandoned crate sits on its own final release forever and so is
              # never "behind". `scripts/cargo-deny.sh` falls back to
              # `nix run nixpkgs#cargo-deny` without this, but having it in the
              # shell keeps the dev-loop run fast.
              cargo-deny

              # JavaScript / TypeScript runtime (for Backstage tooling)
              bun

              # Kubernetes tooling
              kubectl
              k9s
              kubernetes-helm
              k3d
              kindPinned # pinned to match CI and e2e/lib.sh (local e2e cluster on podman)
              argocd
              cilium-cli

              # Talos / bare-metal
              talosctl

              # Container build / supply-chain
              cosign
              syft
              trivy
              grype

              # Repo tooling
              just
              lefthook
              age
              sops
              jq
              git

              # Backups: `apprafter backup create/list/show/check/prune`,
              # `restore` and `export` run restic locally. Held to the runner's
              # minor by `resticWarning` above.
              restic

              # Documentation site. ONE python env — `nix shell
              # nixpkgs#python3Packages.mkdocs-material` ships no `mkdocs`
              # binary, and adding `python3Packages.mkdocs` alongside it
              # yields a second env whose site-packages lacks the theme
              # ("Unrecognised theme name: 'material'"). literate-nav
              # renders the generated CLI reference nav (docsgen SUMMARY.md);
              # redirects is installed for the W5 IA move.
              (python3.withPackages (ps: [
                ps.mkdocs-material
                ps.mkdocs-literate-nav
                ps.mkdocs-redirects
              ]))
            ];

            # mkdocs-material 9.7.6 prints a red MkDocs-2.0 advocacy banner on
            # EVERY mkdocs invocation (material/templates/__init__.py gates it
            # on this variable). It is upstream's opinion of a framework
            # release this site does not run — the line readers react to,
            # "Currently unlicensed - unsuitable for production use", is about
            # MkDocs 2.0 and not about the theme here.
            #
            # Silenced in the devShell rather than in the Justfile because
            # every call site goes through `nix develop`: `just docs-serve`,
            # `just docs-build`, `scripts/docs-check.sh` and release-docs.yml.
            # Three prefixed recipes would leave the CI logs noisy and would
            # miss any future `nix develop --command mkdocs ...` typed by hand.
            #
            # It also shrinks a real hazard: scripts/docs-check.sh tees mkdocs
            # stderr into a file it then pattern-matches, so third-party output
            # in that stream is one grep collision away from a false failure.
            NO_MKDOCS_2_WARNING = "1";

            shellHook = ''
              echo "AppRafter dev shell ready."
              echo
              echo "Useful commands:"
              echo "  just --list      # available targets"
              echo "  just bootstrap   # install git hooks"
              echo "  just lint        # CUE + SPDX + docs + conditional Rust/TS"
              echo "  just e2e-up      # local k3d cluster"
              echo
              ${pkgs.lib.optionalString (rustChannel != null) ''
                case "$(rustc --version 2>/dev/null)" in
                  "rustc ${rustChannel}."*) ;;
                  *) echo "apprafter: {cli,operator,desktop}/rust-toolchain.toml pin Rust ${rustChannel}.x, found '$(rustc --version 2>/dev/null || echo none)' — install it with rustup" >&2 ;;
                esac
              ''}
            '';
          }
          // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
            # D.4b B10: apprafter-os-slots loads libpam at run time (dlopen, never a link, so the
            # CLI starts where libpam is absent). NixOS has no global library directory, so a
            # build in this shell records this path (`option_env!`) and tries it before
            # `libpam.so.0`; the released gnu binary finds libpam through nix-ld instead.
            APPRAFTER_LIBPAM = "${pkgs.linux-pam}/lib/libpam.so.0";
          }));
        }
        // pkgs.lib.optionalAttrs (system == "x86_64-linux") { desktop = desktopShell; };

        # Exposed so `scripts/cue` can reach the pinned binary WITHOUT
        # `nix develop`, whose shellHook prints a banner onto stdout and would
        # corrupt every caller that captures cue's output.
        packages.cue = cuePinned;
        packages.kind = kindPinned;

        formatter = pkgs.nixfmt;
      }
    );
}
