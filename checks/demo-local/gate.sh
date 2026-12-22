#!/usr/bin/env bash
# The local demo of computer use (`just demo-local`, tools/demo-local): walked as
# docs/dev-recipes.md says, on the release binaries and the fake vendor.
# areas: demo-local
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"

check walk --timeout 300 -- bash "$REPO_ROOT/checks/demo-local/walk.sh"
check providers-env --timeout 60 -- bash "$REPO_ROOT/checks/demo-local/providers-env.sh"
check providers --timeout 300 -- bash "$REPO_ROOT/checks/demo-local/providers.sh"
