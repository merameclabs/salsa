#!/usr/bin/env bash
# The merge driver for the generated API clients (tools/merge-sdk, checks/README.md): its
# tests, in a repository of their own with the real spec, gen.py and .gitattributes, merge branches
# that each add an operation (in a worktree too) and one where the spec conflicts.
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"

check unit --timeout 120 -- python3 -m unittest discover -s "$REPO_ROOT/tools/merge-sdk" -p 'test_*.py'
