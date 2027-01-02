{
  description = "Salsa: AI agents that use computers as people do, with a person in charge";

  inputs = {
    # flake.lock pins nixos-unstable to 3ec636362e18 (2026-10), the rev the checks were
    # written against. Update it deliberately, with `nix flake update nixpkgs`.
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # The Ghostty source that libghostty-vt-sys 0.2.2 builds with Zig, pinned to the commit that
    # crate pins, so cargo builds never clone it (GHOSTTY_SOURCE_DIR below).
    ghostty = {
      url = "github:ghostty-org/ghostty/a887df42c56f6de86c0fe6da9c4eeca37931e083";
      flake = false;
    };
    # esctest2, for the terminal's conformance check (`ESCTEST_DIR` below). GPL-2.0: used at test
    # time only, never vendored.
    esctest2 = {
      url = "github:ThomasDickey/esctest2/2798f12149a19c3295e9b4853ab2da4b2eff1b2b";
      flake = false;
    };
  };

  outputs =
    { nixpkgs, rust-overlay, ghostty, esctest2, ... }:
    let
      systems = [
        "aarch64-linux"
        "x86_64-linux"
      ];
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system:
          f (
            import nixpkgs {
              inherit system;
              overlays = [ rust-overlay.overlays.default ];
              # Exactly one unfree package, claude-code, the real MCP host that the MCP
              # checks drive with a scripted model. Nothing else unfree.
              config.allowUnfreePredicate = pkg: builtins.elem (nixpkgs.lib.getName pkg) [ "claude-code" ];
            }
          )
        );
    in
    {
      devShells = forAllSystems (pkgs:
        let
          rust = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          host = pkgs.stdenv.hostPlatform.rust;
          # Host builds link with the toolchain's own lld. GNU ld took 1.2-1.7 GB for each test
          # binary, and the gate links four at once, which drove a 24 GB machine out of memory; lld
          # takes about a third. Only the host's target: the wasm32 build keeps its own linker.
          # What it links has its debug info compressed (zlib): three quarters of a test binary was
          # its line tables, and every test binary carries those of everything it links, so a
          # build's test binaries were 8.4 GB of a slot's disk. A panic's backtrace still has its
          # lines, and gdb and addr2line read it as before; zstd is smaller, and std's backtrace
          # can't read it.
          lld = pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
            "CARGO_TARGET_${host.cargoEnvVarTarget}_RUSTFLAGS" =
              "-C link-arg=-fuse-ld=lld -C link-arg=-B${rust}/lib/rustlib/${host.rustcTarget}/bin/gcc-ld"
              + " -C link-arg=-Wl,--compress-debug-sections=zlib";
          };
          # FreeRDP's shadow server, patched to reset its graphics pipeline in-channel
          # when a client re-advertises, as Windows does from GFX 10.3. A
          # test target only: it stays off PATH, since its binaries share pkgs.freerdp's names,
          # and `salsa-dev testenv rdp --gfx-reset` reaches it through SALSA_SHADOW_GFX_RESET.
          # A second patch, after the first: a GFX 10 client that leaves AVC enabled
          # gets the server's /gfx-avc420 choice, and each new surface starts its H.264 stream
          # with an IDR. A third: with SALSA_SHADOW_AUDIO naming a FIFO,
          # the X11 subsystem plays the PCM written into it to every client's RDPSND, and FreeRDP's
          # FFmpeg DSP sends 16-bit PCM signed. A fourth: with
          # SALSA_SHADOW_DISP set, each client gets a Display Control channel, and a monitor layout
          # resizes the X screen with xrandr, as TigerVNC's Xvnc takes it.
          # A fifth: with SALSA_SHADOW_KERBEROS set, winpr's Kerberos acceptor sends its
          # mechListMIC with its last token and keeps the AP-REP's sequence numbers, as AD does.
          # A sixth, for AAC passthrough: with SALSA_SHADOW_AAC set, the
          # server offers AAC and sends one access unit a wave, as Windows does; without it, no AAC.
          freerdpShadowPatches = [
            ./nix/freerdp-shadow-gfx-reset.patch
            ./nix/freerdp-shadow-avc420.patch
            ./nix/freerdp-shadow-audio.patch
            ./nix/freerdp-shadow-disp.patch
            ./nix/freerdp-shadow-kerberos.patch
            ./nix/freerdp-shadow-aac.patch
          ];
          freerdpGfxReset = pkgs.freerdp.overrideAttrs (old: {
            patches = (old.patches or [ ]) ++ freerdpShadowPatches;
          });
          # MIT's KDC for the test realm (`salsa-dev testenv kdc`), patched to
          # encode an AS-REP's part as EncASRepPart, as AD does: sspi takes no
          # other. A test-time tool, never linked; off PATH, reached through SALSA_KDC_BIN.
          krb5KdcPatches = [ ./nix/krb5-kdc-as-rep-tag.patch ];
          krb5Kdc = pkgs.krb5.overrideAttrs (old: {
            patches = (old.patches or [ ]) ++ krb5KdcPatches;
          });
          shell = {
          packages = [
            rust
            pkgs.cargo-nextest
            pkgs.cargo-deny
            # The fuzz targets (crates/salsa-fuzz), built with `cargo fuzz build
            # --sanitizer none` on this stable toolchain.
            pkgs.cargo-fuzz
            pkgs.cargo-hakari # holds crates/salsa-workspace-hack to the workspace (checks/crates: hack)
            pkgs.just
            pkgs.jq
            # tools/container/publish pushes the image and its tags with crane
            # (image.yml), and container.publish runs it against `crane registry serve`.
            pkgs.crane
            # A local ACME server (and its DNS) for the edge's ACME client's
            # tests (crates/salsa-edge/src/acme_tests.rs).
            pkgs.pebble
            pkgs.nodejs_24
            # The browser's WASM codecs (crates/salsa-codecs). Its version is the crate's
            # wasm-bindgen pin (0.2.129 at this nixpkgs), which web/scripts/codecs.mjs checks.
            pkgs.wasm-bindgen-cli
            # The OpenAPI checks validate the document and the live API's responses.
            # The Python SDK's toolchain (sdk/python) and the vendor SDKs its adapters are
            # contract-tested with. openai-agents is 0.20.0, the last release
            # that takes openai<3 (this nixpkgs' 0.22.0 needs openai>=3); its websockets<17 bound
            # is relaxed, as nothing here uses the realtime API.
            (pkgs.python3.withPackages (ps:
              let
                openaiAgents = ps.openai-agents.overridePythonAttrs (old: {
                  version = "0.20.0";
                  src = ps.fetchPypi {
                    pname = "openai_agents";
                    version = "0.20.0";
                    hash = "sha256-prN5VId4aKwjOHaifaseKkYcU+y9X89uGeLSdtPoSM0=";
                  };
                  dependencies = old.dependencies ++ [ ps.websockets ];
                  pythonRelaxDeps = [ "websockets" ];
                });
              in [
                ps.openapi-spec-validator
                ps.jsonschema
                ps.anthropic
                ps.openai
                openaiAgents
                ps.google-genai
                ps.httpx
                ps.cryptography
                ps.pytest
                ps.mypy
                ps.hatchling
                ps.pip
              ]))
            pkgs.ruff
            # The stand-ins for a sandbox's WebSocket front: websocat (E2B's SSH recipe,
            # `--binary`) and websockify (as E2B's desktops run it, noVNC's), behind
            # `salsa-dev testenv wsproxy`.
            pkgs.websocat
            # websockify 0.13.0's build runs its test suite, two of whose JWT token-plugin tests fail
            # under this nixpkgs' jwcrypto (it now refuses their 72-bit HMAC key). Salsa's checks and
            # E2B use no token plugin, so those two are skipped; every other test runs.
            (pkgs.python3Packages.websockify.overridePythonAttrs (old: {
              disabledTests = (old.disabledTests or [ ]) ++ [
                "test_symmetric_jws_token_plugin"
                "test_symmetric_jws_token_plugin_with_illigal_key_exception"
              ];
            }))
            pkgs.curl
            pkgs.openssh
            # The store on Postgres: the server that `tools/pg-scratch` starts in
            # a scratch directory for the store's tests, and its own `psql`. A test-time tool: the
            # build links no libpq (the client is crates/salsa-control/src/db/pg.rs).
            pkgs.postgresql
            # `tools/pg-scratch --tls`'s CA and server certificate.
            pkgs.openssl
            # pgrep and ps, for the adapter-lifecycle check (the host may not have them).
            pkgs.procps
            # salsa-adapter's scripts tests run the job scripts under dash too, Debian's
            # and Ubuntu's /bin/sh.
            pkgs.dash
            # In the test sshd's shells (salsa-dev testenv sshd), for trying a terminal by hand.
            pkgs.htop
            pkgs.vim
            pkgs.less
            pkgs.tmux
            # The terminal's conformance and policy checks: vttest, sz/rz (ZMODEM) and fzf.
            pkgs.vttest
            pkgs.lrzsz
            pkgs.fzf
            # Builds libghostty-vt (salsa-term's engine); that Ghostty commit needs Zig >= 0.15.2.
            pkgs.zig_0_15
            # The Windows client, cross-built with Zig as its linker and C
            # compiler (`just client-windows`), for rust-toolchain.toml's x86_64-pc-windows-gnu.
            pkgs.cargo-zigbuild
            pkgs.cmake
            pkgs.pkg-config
            # libaom's build generates its run-time CPU dispatch with Perl.
            pkgs.perl
            # The test IdP (salsa-dev testenv idp, just dev-login): Dex 2.45.
            pkgs.dex-oidc
            # The private network namespace checks: `ip`, to put
            # extra addresses on lo.
            pkgs.iproute2
            # The [compartments] checks look accounts up (getent passwd).
            pkgs.getent
            # The VNC desktop (salsa-dev testenv vnc, the e2e tests and the checks): an X
            # server, a VNC server, a terminal, and X tools to read the screen, the pointer and
            # the buttons and to resize. GPL test-time tools, never linked or vendored.
            pkgs.xvfb
            pkgs.x11vnc
            pkgs.xterm
            pkgs.xwd
            pkgs.xdotool
            pkgs.xev
            pkgs.xrandr
            # ffplay plays a test pattern on the desktop for the demo and the checks
            # by hand (`SDL_VIDEODRIVER=x11`), and nasm assembles libaom's x86_64 code (and
            # OpenH264's, in a build with it) when the encoder is built there (aarch64 uses its
            # own assembly); libaom's build also takes cmake and perl, above. Test- and build-time
            # tools, never linked.
            pkgs.ffmpeg
            pkgs.nasm
            # The RDP desktop: FreeRDP 3's shadow server shares an Xvfb desktop over RDP
            # (salsa-dev testenv rdp), winpr-hash checks the testenv's SAM line, xfreerdp is for
            # people, and xmessage is the demo's button. GPL and Apache test-time tools, never
            # linked or vendored.
            pkgs.freerdp
            pkgs.xmessage
            # The clipboard: xclip reads and sets a testenv's X selections, for the checks
            # and the e2e helpers. A GPL test-time tool, never linked or vendored.
            pkgs.xclip
            # The resizable desktop (salsa-dev testenv rdp --resize): TigerVNC's Xvnc, an X
            # server whose RandR takes any size, where Xvfb keeps its first. The
            # shadow server shares it; its own VNC port stays closed (-rfbport -1 with a unix
            # socket). A GPL test-time tool, never linked or vendored.
            pkgs.tigervnc
            # The quick start (README.md): NSS's certutil, with which its Linux step trusts the
            # quick start's authority in Chromium's certificate database, and which its e2e test
            # (app-quick-start.spec.ts) runs as written. A test-time tool, never linked.
            pkgs.nss.tools
          ];

          SALSA_DEVSHELL = "1";
          # nixpkgs' glibc 2.44 marks malloc's heap and arenas MADV_HUGEPAGE by default, and with
          # THP's defrag=madvise each fault there compacts memory synchronously: a machine-wide
          # stall under memory pressure, which builds, links and browser runs then die of (rust-lld,
          # node, postgres, python). Off for everything the dev shell starts; salsa serve sets the same
          # for itself and its children (salsa-supervisor's MALLOC_TUNABLES), and keeps this.
          GLIBC_TUNABLES = "glibc.malloc.hugetlb=0";
          GHOSTTY_SOURCE_DIR = "${ghostty}";
          ESCTEST_DIR = "${esctest2}";
          # Without this, debug builds and tests link an unoptimized (Debug) engine.
          LIBGHOSTTY_VT_SYS_OPTIMIZE = "ReleaseFast";
          PLAYWRIGHT_BROWSERS_PATH = "${pkgs.playwright-driver.browsers}";
          # The browsers' fonts, the same on every machine: the guides' pictures are compared with
          # committed ones, and a host's own fonts would make them stale.
          # Only these: fontconfig's own rules, less the two that read the user's and the
          # machine's settings, so that a host's fonts and its /etc/fonts take no part.
          FONTCONFIG_FILE =
            let
              rules = pkgs.runCommand "salsa-fonts-conf.d" { } ''
                mkdir $out
                for f in ${pkgs.fontconfig.out}/etc/fonts/conf.d/*.conf; do
                  case $(basename $f) in
                    50-user.conf | 51-local.conf) ;;
                    *) ln -s $(readlink -f $f) $out/ ;;
                  esac
                done
              '';
            in
            pkgs.writeText "salsa-fonts.conf" ''
              <?xml version="1.0"?>
              <!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
              <fontconfig>
                <include ignore_missing="yes">${rules}</include>
                <dir>${pkgs.noto-fonts}</dir>
                <dir>${pkgs.noto-fonts-color-emoji}</dir>
                <dir>${pkgs.liberation_ttf}</dir>
                <match target="pattern">
                  <edit name="antialias" mode="assign"><bool>true</bool></edit>
                  <edit name="hinting" mode="assign"><bool>true</bool></edit>
                  <edit name="hintstyle" mode="assign"><const>hintslight</const></edit>
                  <edit name="rgba" mode="assign"><const>rgb</const></edit>
                  <edit name="lcdfilter" mode="assign"><const>lcddefault</const></edit>
                </match>
                <cachedir prefix="xdg">fontconfig</cachedir>
              </fontconfig>
            '';
          PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS = "true";
          SALSA_PLAYWRIGHT_VERSION = pkgs.playwright-driver.version;
          # gh reads it: tools/container/publish makes the release in this repository whatever the
          # checkout's remotes are.
          GH_REPO = "merameclabs/salsa";
          # Dex's login page templates, for salsa-dev testenv idp.
          SALSA_DEX_WEB = "${pkgs.dex-oidc}/share/web";
          # util-linux's unshare (--map-current-user), for the private network namespace checks.
          # util-linux itself stays off PATH: its setsid and script would replace the host's.
          SALSA_UNSHARE = "${pkgs.util-linux.bin}/bin/unshare";
          # The patched shadow server (freerdpGfxReset above), for `salsa-dev testenv
          # rdp --gfx-reset`.
          SALSA_SHADOW_GFX_RESET = "${freerdpGfxReset}/bin/freerdp-shadow-cli";
          # xrdp, for `salsa-dev testenv xrdp`: off PATH, as only that runs it.
          SALSA_XRDP = "${pkgs.xrdp}";
          # The patched MIT KDC's programs (krb5Kdc above), for `salsa-dev testenv kdc`.
          SALSA_KDC_BIN = "${krb5Kdc}/bin";
          # Nixpkgs' Claude Code (2.1.308), for the MCP checks only. Off PATH: a claude there
          # would shadow the person's own Claude Code.
          SALSA_CLAUDE = "${pkgs.claude-code}/bin/claude";
        } // lld;
          # The benchmark beside Apache Guacamole (bench/README.md): the default shell, and what
          # only the benchmark runs. Test-time tools, never linked or vendored; bench/README.md
          # lists their licences.
          # nixpkgs lists both of Guacamole's packages for x86 alone. Its guacamole-client is
          # Apache's own guacamole-1.6.0.war, fetched as released, and a .war runs wherever Java
          # does; guacd builds on aarch64 as it is (Apache's own images are built for arm64 too).
          anyLinux = p: p.overrideAttrs (old: {
            meta = old.meta // { platforms = pkgs.lib.platforms.linux; };
          });
          guacamoleClient = anyLinux pkgs.guacamole-client;
          # guacd sets up FreeRDP's GDI before it connects, which FreeRDP took until 3.30;
          # from 3.31 that asserts (the GDI needs the cache a connection makes) and every RDP
          # connection ends there. So this guacd is built with FreeRDP 3.30.0, the last it runs with.
          freerdpForGuacd = pkgs.freerdp.overrideAttrs (old: {
            version = "3.30.0";
            src = old.src.override {
              tag = "3.30.0";
              hash = "sha256-Fy7TB7cRHXB86deb86eg05Cwf9SHU0C/Qnfj5Ylmjug=";
            };
          });
          guacamoleServer = anyLinux (pkgs.guacamole-server.override { freerdp = freerdpForGuacd; });
          benchVersions = {
            guacamole-server = pkgs.guacamole-server.version;
            guacamole-client = pkgs.guacamole-client.version;
            tomcat = pkgs.tomcat9.version;
            java = pkgs.jdk21_headless.version;
            nginx = pkgs.nginx.version;
            xrdp = pkgs.xrdp.version;
            guacd-freerdp = freerdpForGuacd.version;
            tigervnc = pkgs.tigervnc.version;
            openssh = pkgs.openssh.version;
            ethtool = pkgs.ethtool.version;
            xfwm4 = pkgs.xfwm4.version;
            xfdesktop = pkgs.xfdesktop.version;
            xfce4-panel = pkgs.xfce4-panel.version;
            xfce4-terminal = pkgs.xfce4-terminal.version;
            iproute2 = pkgs.iproute2.version;
            dex = pkgs.dex-oidc.version;
          };
        in {
        default = pkgs.mkShell shell;
        bench = pkgs.mkShell (shell // {
          packages = shell.packages ++ [
            # Guacamole as its manual deploys it: guacd, and the web application on Tomcat 9
            # behind nginx.
            guacamoleServer
            pkgs.nginx
            # The desktops: Xfce on TigerVNC's Xvnc (xfconf is its settings' D-Bus service), and
            # xrdp in front of one for RDP.
            pkgs.xfwm4
            pkgs.xfconf
            pkgs.xfdesktop
            pkgs.xfce4-panel
            pkgs.xfce4-terminal
            pkgs.xrdp
            # The shaped link: tc's netem and tbf (iproute2, above) shape it, and ethtool turns
            # segmentation offload off on it.
            pkgs.ethtool
          ];
          SALSA_BENCH_SHELL = "1";
          SALSA_BENCH_GUACAMOLE_WAR = "${guacamoleClient}/webapps/guacamole.war";
          SALSA_BENCH_TOMCAT = "${pkgs.tomcat9}";
          SALSA_BENCH_JAVA = "${pkgs.jdk21_headless}";
          SALSA_BENCH_XRDP = "${pkgs.xrdp}";
          # Where the desktops' Xfce finds its menu (garcon's xfce-applications.menu).
          SALSA_BENCH_XDG_CONFIG_DIRS = "${pkgs.garcon}/etc/xdg";
          # util-linux's nsenter, unshare and mount, off PATH as SALSA_UNSHARE is.
          SALSA_BENCH_UTIL_LINUX = "${pkgs.util-linux.bin}/bin";
          SALSA_BENCH_VERSIONS = builtins.toJSON benchVersions;
        });
      });

      # The programs of an office computer beside its browser, for the tasks a real model is given
      # there (tools/harness/office-tasks): a spreadsheet and documents, files, PDFs, plain text and
      # archives, and the window manager that puts a title on their windows. 1.8 GB, so in no
      # shell: `nix build .#office-apps` makes them, and whoever runs such tasks does. GPL, LGPL
      # and MPL test-time tools, never linked, vendored or shipped.
      packages = forAllSystems (pkgs: {
        office-apps = pkgs.buildEnv {
          name = "office-apps";
          paths = [
            pkgs.libreoffice
            pkgs.thunar
            pkgs.xpdf
            pkgs.mousepad
            pkgs.xarchiver
            pkgs.xfwm4
            # The bar with the menu and the open windows, its menu's list, Xfce's settings, and the
            # session bus they are asked over.
            pkgs.xfce4-panel
            pkgs.garcon
            pkgs.xfconf
            pkgs.dbus
            # What kind of file each is and its icon, and the letters of a PDF that brings none.
            pkgs.shared-mime-info
            pkgs.adwaita-icon-theme
            pkgs.liberation_ttf
          ];
          pathsToLink = [
            "/bin"
            "/share"
            "/etc/xdg"
          ];
        };
      });
    };
}
