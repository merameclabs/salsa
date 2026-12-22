# shellcheck shell=bash disable=SC2034  # FROM_FILE and providers_note are the caller's
# The local demo's keys file, providers.env (demo-local.sh sources this):
# read_providers_file. checks/demo-local/providers-env.sh tries its lines.
#
# It reads these globals: VENDORS ("KIND PREFIX MODEL" each) and PROVIDERS_FILE, and sets
# FROM_FILE[NAME] (an associative array the caller declared) and providers_note (why the file
# wasn't read, or nothing).

# The value's three forms, after NAME= and any spaces, as a shell reads them: a double-quoted
# string, a single-quoted one, or one unquoted word; each may be followed by spaces and a # comment
# (an unquoted word's # starts one only after a space, as in a shell: abc#def is one word).
PROVIDERS_ENV_DQ='^"([^"]*)"[[:space:]]*(#.*)?$'
PROVIDERS_ENV_SQ="^'([^']*)'[[:space:]]*(#.*)?\$"
PROVIDERS_ENV_WORD='^([^[:space:]"'"'"']*)([[:space:]]+(#.*)?)?$'

# read_providers_file: the file's variables of the vendors' into FROM_FILE, if only its owner, who
# is this user, may read it. Its lines are NAME=value (or export NAME=value, the value in quotes or
# not, a # comment after it), # comments and blank lines. A line it can't read is left out, named
# by its number. A line is never printed: it may hold a key.
read_providers_file() {
  local owner mode n=0 line name value known v
  [[ -e $PROVIDERS_FILE ]] || return 0
  if [[ ! -f $PROVIDERS_FILE ]]; then
    providers_note="$PROVIDERS_FILE isn't a file: not read"
    return 0
  fi
  read -r owner mode < <(stat -L -c '%u %a' -- "$PROVIDERS_FILE")
  if [[ $owner != "$(id -u)" ]]; then
    providers_note="$PROVIDERS_FILE isn't yours (its owner is uid $owner): not read"
    return 0
  fi
  if ((8#$mode & 8#077)); then
    providers_note="$PROVIDERS_FILE may be read by others (mode $(printf "%04o" "$((8#$mode))")): not read. Make it yours alone (chmod 600 $PROVIDERS_FILE) and start again"
    return 0
  fi
  while IFS= read -r line || [[ -n $line ]]; do
    n=$((n + 1))
    line=${line%$'\r'}
    [[ $line =~ ^[[:space:]]*(#|$) ]] && continue
    if ! [[ $line =~ ^[[:space:]]*(export[[:space:]]+)?([A-Za-z_][A-Za-z0-9_]*)=(.*)$ ]]; then
      echo "demo-local: $PROVIDERS_FILE, line $n isn't NAME=value: left out" >&2
      continue
    fi
    name=${BASH_REMATCH[2]} value=${BASH_REMATCH[3]}
    value=${value#"${value%%[![:space:]]*}"}
    if [[ $value =~ $PROVIDERS_ENV_DQ || $value =~ $PROVIDERS_ENV_SQ || $value =~ $PROVIDERS_ENV_WORD ]]; then
      value=${BASH_REMATCH[1]}
    else
      echo "demo-local: $PROVIDERS_FILE, line $n: the value of $name isn't one word or one quoted string (a comment after it starts with a space and #): left out" >&2
      continue
    fi
    known=0
    for v in "${VENDORS[@]}"; do
      read -r _ v _ <<<"$v"
      if [[ $name == "${v}_API_KEY" || $name == "${v}_BASE_URL" || $name == "${v}_MODEL" || $name == "${v}_CA_FILE" ]]; then known=1; fi
    done
    if ((known)); then
      FROM_FILE[$name]=$value
    else
      echo "demo-local: $PROVIDERS_FILE, line $n: $name isn't a variable demo-local reads (the vendors': ${VENDORS[*]%% *}): left out" >&2
    fi
  done <"$PROVIDERS_FILE"
}
