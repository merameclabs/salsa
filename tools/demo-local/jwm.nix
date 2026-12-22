# The local demo's window manager: nixpkgs' jwm (the flake's pinned nixpkgs, passed as `nixpkgs`),
# with jwm-tray-click.patch, so that a click on the bar's buttons opens what they name however fast
# its release follows its press. tools/demo-local/demo-local.sh builds it, once for each version of
# this file, the patch and flake.lock (a link in ~/.cache/salsa-demo-local keeps the result):
#   nix build --impure --out-link LINK -f tools/demo-local/jwm.nix --arg nixpkgs PATH
{ nixpkgs }:
let
  pkgs = import nixpkgs { system = builtins.currentSystem; };
in
pkgs.jwm.overrideAttrs (old: {
  patches = (old.patches or [ ]) ++ [ ./jwm-tray-click.patch ];
})
