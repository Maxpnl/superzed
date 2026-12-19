#!/bin/bash
# superzed-lock: lock fra chat Claude che lavorano nello stesso repo.
#
# I lock stanno in <git-common-dir>/dev-locks: li vedono il checkout principale e
# tutti i worktree, non entrano mai in un commit.
#
#   edit:<cartella>   preso DA SOLO alla prima modifica di un file di quella cartella
#                     nel checkout principale; vale 2 h dall'ultima modifica.
#   run:<nome>        preso DA SOLO per la durata di un lancio pesante (build, test),
#                     al più 1 h; in coda fino a SUPERZED_LOCK_WAIT secondi (480).
#
# Niente worktree nuovi: `git worktree add` e i worktree di Claude Code vengono fermati;
# quelli che esistono già continuano a funzionare.
#
# Le build vanno nella cartella del progetto (quella che dice cargo): un CARGO_TARGET_DIR o un
# --target-dir inventato viene fermato. Chi ha bisogno di una cartella separata la chiede con
# `build temp`: nasce dentro la cartella del progetto, col nome della chat e il motivo.
# A fine chat parte la pulizia (superzed-build-clean): toglie le temporanee dimenticate e
# riporta sotto il tetto le cartelle di build registrate.
#
# Uso a mano:
#   superzed-lock elenco
#   superzed-lock prendi <risorsa> "<cosa sto facendo>"
#   superzed-lock lascia <risorsa> [--forza]
#   superzed-lock lascia-tutti
#   superzed-lock build temp "<perché>"
#   superzed-lock build lascia <percorso> [--forza]
#   superzed-lock build elenco
#   superzed-lock build pulisci
#
# Configurazione del progetto, opzionale: <radice>/.superzed/lock.conf
#   off                                  niente lock in questo repo
#   main <branch>                        branch del checkout principale
#   free <glob>                          altri percorsi fuori dai lock
#   run <risorsa> <coda|no> <regex ERE>  lancio da serializzare (sostituisce il default);
#                                        la regex vede un comando alla volta, senza il
#                                        testo tra apici: ancorala con ^
#   build <GB> [giorni] | build no       tetto e giorni di fermo delle cartelle di build di
#                                        questo repo, o fuori dalla pulizia
#
# I sottocomandi hook-* li chiama il settings.json di superzed (JSON su stdin).
# Una guardia rotta non deve fermare il lavoro: senza jq o perl, o fuori da git, esce 0.
set -u

TTL_EDIT=7200
TTL_RUN=3600
WAIT_RUN="${SUPERZED_LOCK_WAIT:-480}"
ME="${SUPERZED_LOCK_OWNER:-${CLAUDE_CODE_SESSION_ID:-}}"
DEFAULT_RUN_RE='^(cargo([[:space:]]+\+[^[:space:]]+)?[[:space:]]+(test|build|check|clippy|nextest|bench)|(npm|pnpm|yarn|bun)[[:space:]]+(run[[:space:]]+)?(test|build|typecheck)|(npx|pnpm[[:space:]]+exec|yarn[[:space:]]+exec)[[:space:]]+(--no-install[[:space:]]+)?(vitest|jest|playwright|tsc)|pytest|python3?[[:space:]]+-m[[:space:]]+pytest|go[[:space:]]+(test|build)|swift[[:space:]]+(build|test)|xcodebuild|(\./)?gradlew)([[:space:]]|$)'

COMMON="" LOCKS="" MAIN_ROOT="" MAIN_BRANCH="" OFF=0 OWN_LOCK=0
CARGO_BIN="${SUPERZED_LOCK_CARGO:-cargo}"
# registro delle cartelle di build e cartelle già guardate, accanto a bin/ (comuni a tutte le chat)
DATA="$(cd "$(dirname "$0")/.." 2>/dev/null && pwd -P)"
REG="$DATA/build-dirs"
SEEN="$DATA/build-seen"
WS_ROOT="" WS_BUILD="" WS_TARGET="" TEMP_DIR=""
FREE=() RUN_RES=() RUN_MODE=() RUN_RE=()

# real_dir <cartella>: percorso reale (symlink risolti) anche se la cartella non esiste ancora
real_dir() {
  local d="$1" rest="" r
  while [ -n "$d" ] && [ "$d" != "/" ] && [ ! -d "$d" ]; do
    rest="/$(basename "$d")$rest"; d="$(dirname "$d")"
  done
  r="$(cd -P "${d:-/}" 2>/dev/null && pwd -P)" || r="$d"
  [ "$r" = "/" ] && r=""
  printf '%s' "$r$rest"
}

existing() { local d="$1"; while [ -n "$d" ] && [ ! -d "$d" ]; do d="$(dirname "$d")"; done; printf '%s' "${d:-/}"; }

# repo_of <cartella>: imposta COMMON, LOCKS, MAIN_ROOT e la configurazione; 1 se non c'è un repo
# o se il repo ha `off` (allora OFF=1). Con OWN_LOCK=1 il repo ha i suoi lock: valgono solo le
# guardie che non li toccano.
repo_of() {
  local d f kind a b rest
  OFF=0 OWN_LOCK=0
  d="$(existing "$1")"
  COMMON="$(git -C "$d" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" || return 1
  [ "$(basename "$COMMON")" = ".git" ] || return 1
  COMMON="$(real_dir "$COMMON")"
  MAIN_ROOT="$(dirname "$COMMON")"
  LOCKS="$COMMON/dev-locks"
  MAIN_BRANCH="" FREE=() RUN_RES=() RUN_MODE=() RUN_RE=()
  # un progetto con il suo dev-lock.sh (giunti-pos) si gestisce da solo: due hook in parallelo
  # sugli stessi lock si ruberebbero la directory
  if [ -f "$MAIN_ROOT/.claude/settings.json" ] && grep -q 'dev-lock\.sh' "$MAIN_ROOT/.claude/settings.json"; then
    OWN_LOCK=1
  fi
  f="$MAIN_ROOT/.superzed/lock.conf"
  if [ -f "$f" ]; then
    while read -r kind a b rest || [ -n "$kind" ]; do
      case "$kind" in
        off) OFF=1 ;;
        main) MAIN_BRANCH="$a" ;;
        free) FREE+=("$a") ;;
        run)
          if [ -n "$a" ] && [ -n "$rest" ]; then
            RUN_RES+=("$a"); RUN_MODE+=("$b"); RUN_RE+=("$rest")
          fi ;;
      esac
    done < "$f"
  fi
  [ "$OFF" = 1 ] && return 1
  if [ "${#RUN_RES[@]}" -eq 0 ]; then
    RUN_RES=("run:test"); RUN_MODE=("coda"); RUN_RE=("$DEFAULT_RUN_RE")
  fi
  if [ -z "$MAIN_BRANCH" ]; then
    MAIN_BRANCH="$(git -C "$MAIN_ROOT" symbolic-ref --short refs/remotes/origin/HEAD 2>/dev/null)"
    MAIN_BRANCH="${MAIN_BRANCH#origin/}"
  fi
  if [ -z "$MAIN_BRANCH" ]; then
    for b in main master; do
      if git -C "$MAIN_ROOT" show-ref --verify -q "refs/heads/$b"; then MAIN_BRANCH="$b"; break; fi
    done
  fi
  # senza un branch principale noto le regole sul branch tacciono (si dichiara con `main <branch>`)
  return 0
}

# in_main_checkout <cartella>: la cartella sta nel checkout principale (non in un worktree,
# anche se annidato sotto la radice)?
in_main_checkout() {
  local top
  top="$(git -C "$(existing "$1")" rev-parse --show-toplevel 2>/dev/null)" || return 1
  [ "$(real_dir "$top")" = "$MAIN_ROOT" ]
}

# nomi dei lock come directory: % e / codificati, così a/b e a__b restano distinti
enc() { printf '%s' "$1" | sed -e 's/%/%25/g' -e 's#/#%2F#g'; }
dec() { printf '%s' "$1" | sed -e 's#%2F#/#g' -e 's/%25/%/g'; }
# GNU stat prende -f per «filesystem» e stamperebbe altro: il formato si sceglie una volta
if stat -c %Y / >/dev/null 2>&1; then
  mtime() { stat -c %Y "$1" 2>/dev/null || echo 0; }
else
  mtime() { stat -f %m "$1" 2>/dev/null || echo 0; }
fi
ttl_of() { case "$1" in edit:*) echo "$TTL_EDIT" ;; *) echo "$TTL_RUN" ;; esac; }
age_of() { echo $(( $(date +%s) - $(mtime "$LOCKS/$(enc "$1")/info") )); }
owner_of() { sed -n 1p "$LOCKS/$(enc "$1")/info" 2>/dev/null; }
what_of() { sed -n 3p "$LOCKS/$(enc "$1")/info" 2>/dev/null; }
expired() { [ "$(age_of "$1")" -gt "$(ttl_of "$1")" ]; }
short() { printf '%s' "$1" | cut -c1-8; }
write_info() { printf '%s\n%s\n%s\n' "$2" "$(date +%s)" "$3" > "$LOCKS/$(enc "$1")/info"; }

# take <risorsa> <chi> <cosa> → 0 preso (o già mio), 1 tenuto da un'altra chat
take() {
  local res="$1" who="$2" what="$3" d
  d="$LOCKS/$(enc "$res")"
  mkdir -p "$LOCKS" 2>/dev/null || return 0
  if mkdir "$d" 2>/dev/null; then write_info "$res" "$who" "$what"; return 0; fi
  if [ "$(owner_of "$res")" = "$who" ]; then touch "$d/info"; return 0; fi
  # una directory appena creata da un'altra chat può non avere ancora info: non è scaduta.
  # Lo scaduto si sposta con mv (atomico): fra due chat che lo vedono scaduto ne vince una.
  if [ -f "$d/info" ] && expired "$res" && mv "$d" "$d.scaduto.$$" 2>/dev/null; then
    rm -rf "$d.scaduto.$$"
    if mkdir "$d" 2>/dev/null; then write_info "$res" "$who" "$what"; return 0; fi
  fi
  return 1
}

release() { # release <risorsa> <chi> [--forza]
  local d="$LOCKS/$(enc "$1")"
  [ -d "$d" ] || return 0
  if [ "$(owner_of "$1")" = "$2" ] || [ "${3:-}" = "--forza" ]; then rm -rf "$d"; return 0; fi
  return 1
}

each_lock() {
  [ -d "$LOCKS" ] || return 0
  local d
  for d in "$LOCKS"/*/; do
    [ -f "${d}info" ] || continue
    dec "$(basename "$d")"; echo
  done
}

release_all() { # release_all <chi>
  local res
  each_lock | while IFS= read -r res; do
    [ "$(owner_of "$res")" = "$1" ] && rm -rf "$LOCKS/$(enc "$res")"
  done
}

list() {
  local res state
  each_lock | while IFS= read -r res; do
    state=""; expired "$res" && state=" (SCADUTO)"
    printf '%s  chat %s  da %s min%s  %s\n' "$res" "$(short "$(owner_of "$res")")" \
      "$(( $(age_of "$res") / 60 ))" "$state" "$(what_of "$res")"
  done
}

held_msg() {
  printf 'Lock «%s» tenuto dalla chat %s (ultima attività %s min fa): %s. Aspetta, lavora su altro o chiedi all'"'"'owner; se quella chat è chiusa: superzed-lock lascia %s --forza' \
    "$1" "$(short "$(owner_of "$1")")" "$(( $(age_of "$1") / 60 ))" "$(what_of "$1")" "$1"
}

deny() {
  jq -nc --arg r "$1" '{hookSpecificOutput:{hookEventName:"PreToolUse",permissionDecision:"deny",permissionDecisionReason:$r}}'
  exit 0
}

others_editing() { # un lock edit:* vivo di un'altra chat?
  local res
  each_lock | while IFS= read -r res; do
    case "$res" in edit:*) [ "$(owner_of "$res")" != "$1" ] && ! expired "$res" && { echo "$res"; break; } ;; esac
  done
}

is_free() { # is_free <percorso relativo alla radice>
  local g
  case "$1" in docs/*|.claude/*|.superzed/*|*.md) return 0 ;; */*) ;; *) return 0 ;; esac
  for g in "${FREE[@]+"${FREE[@]}"}"; do
    # shellcheck disable=SC2254
    case "$1" in $g) return 0 ;; esac
  done
  return 1
}

# ws_row <workspace_root>: WS_* dalla sua riga del registro; 1 se non c'è
ws_row() {
  local ws b t
  WS_ROOT="" WS_BUILD="" WS_TARGET=""
  [ -f "$REG" ] || return 1
  while IFS=$'\t' read -r ws b t; do
    if [ "$ws" = "$1" ] && [ -n "$b" ] && [ -n "$t" ]; then WS_ROOT="$ws" WS_BUILD="$b" WS_TARGET="$t"; return 0; fi
  done < "$REG"
  return 1
}

# seen_ws <cartella>: 0 se la cartella è già stata guardata, e stampa il suo workspace (vuoto se
# non è in un workspace cargo)
seen_ws() {
  local d ws
  [ -f "$SEEN" ] || return 1
  while IFS=$'\t' read -r d ws; do
    if [ "$d" = "$1" ]; then printf '%s' "$ws"; return 0; fi
  done < "$SEEN"
  return 1
}

# RUSTUP_AUTO_INSTALL=0: un hook non deve far scaricare una toolchain
cargo_in() {
  (cd "$1" 2>/dev/null && env -u CARGO_TARGET_DIR -u CARGO_BUILD_TARGET_DIR -u CARGO_BUILD_BUILD_DIR RUSTUP_AUTO_INSTALL=0 "$CARGO_BIN" "${@:2}" 2>/dev/null)
}

# register_workspace <cartella>: 0 e WS_ROOT/WS_BUILD/WS_TARGET se la cartella sta in un workspace
# cargo, che entra nel registro. Per una cartella già vista non lancia cargo.
# Lanciare cargo in una cartella esegue ciò che il repo configura (toolchain, config): si chiama
# solo dove cargo è già stato lanciato per scelta della chat o dell'utente, mai da soli.
register_workspace() {
  local dir="$1" ws manifest meta b t
  WS_ROOT="" WS_BUILD="" WS_TARGET=""
  [ -n "$DATA" ] && [ -d "$dir" ] || return 1
  if ws="$(seen_ws "$dir")"; then
    [ -n "$ws" ] && ws_row "$ws"
    return
  fi
  # senza cargo non si segna niente: quando torna, la cartella si riguarda
  command -v "$CARGO_BIN" >/dev/null 2>&1 || return 1
  manifest="$(cargo_in "$dir" locate-project --workspace --message-format plain)" || manifest=""
  ws="${manifest%/Cargo.toml}"
  if [ -n "$manifest" ] && [ "$ws" != "$manifest" ] && ! ws_row "$ws"; then
    meta="$(cargo_in "$ws" metadata --format-version 1 --no-deps --offline)" || meta=""
    b="$(printf '%s' "$meta" | jq -r '.build_directory // .target_directory // ""' 2>/dev/null)"
    t="$(printf '%s' "$meta" | jq -r '.target_directory // ""' 2>/dev/null)"
    case "$b$t" in *$'\t'*|*$'\n'*) b="" ;; esac
    case "$b" in /*) ;; *) b="" ;; esac
    case "$t" in /*) ;; *) b="" ;; esac
    [ -n "$b" ] && printf '%s\t%s\t%s\n' "$ws" "$b" "$t" >> "$REG"
  fi
  if ws_row "$ws"; then printf '%s\t%s\n' "$dir" "$ws" >> "$SEEN"; return 0; fi
  printf '%s\t\n' "$dir" >> "$SEEN"
  return 1
}

# is_temp <percorso> <cartella del comando>: è una cartella temporanea registrata, cioè
# <cartella di build del registro>/superzed-temp/<nome> con il suo info? Imposta TEMP_DIR.
is_temp() {
  local p="$1" parent b ws rb t
  TEMP_DIR=""
  case "$p" in /*) ;; *) p="$2/$p" ;; esac
  p="$(real_dir "$p")"
  [ -f "$p/info" ] || return 1
  parent="$(dirname "$p")"
  [ "$(basename "$parent")" = superzed-temp ] || return 1
  b="$(dirname "$parent")"
  [ -f "$REG" ] || return 1
  while IFS=$'\t' read -r ws rb t; do
    if [ -n "$rb" ] && [ "$(real_dir "$rb")" = "$b" ]; then TEMP_DIR="$p"; return 0; fi
  done < "$REG"
  return 1
}

# build_dir_values <segmento>: un valore per riga per ogni modo di spostare la cartella di build.
# Il segmento arriva senza il testo tra apici: un valore tra apici si vede come "" o \x27\x27.
QUOTED_CONFIG='?config tra apici'

build_dir_values() {
  local T=() i=0 n w next cargo=0
  read -ra T <<< "$1" || true
  n="${#T[@]}"
  words "$1"
  case "${W[0]:-}" in cargo|cargo-*|cross) cargo=1 ;; esac
  while [ "$i" -lt "$n" ]; do
    w="${T[$i]}" next=""
    [ "$((i + 1))" -lt "$n" ] && next="${T[$((i + 1))]}"
    case "$w" in
      CARGO_TARGET_DIR=*|CARGO_BUILD_TARGET_DIR=*|CARGO_BUILD_BUILD_DIR=*) echo "${w#*=}" ;;
    esac
    if [ "$cargo" = 1 ]; then
      case "$w" in
        --target-dir=*) echo "${w#--target-dir=}" ;;
        --target-dir) echo "$next" ;;
        --config=build.target-dir=*|--config=build.build-dir=*) echo "${w#--config=build.*-dir=}" ;;
        --config=\'*|--config=\"*) echo "$QUOTED_CONFIG" ;;
        --config) case "$next" in
          build.target-dir=*|build.build-dir=*) echo "${next#build.*-dir=}" ;;
          \'*|\"*) echo "$QUOTED_CONFIG" ;;
        esac ;;
      esac
    fi
    i=$((i + 1))
  done
}

BUILD_DIR_MSG='Le build vanno nella cartella del progetto, non in una inventata. Se ti serve davvero una cartella separata: `superzed-lock build temp "<perché>"`, usa il prefisso che stampa e a fine lavoro `superzed-lock build lascia <percorso>`.'

# guard_build_dirs <cartella del comando> <comando>: ferma una cartella di build che non è una
# temporanea registrata; l'uso di una temporanea la tiene viva
guard_build_dirs() {
  local seg value
  while IFS= read -r seg; do
    while IFS= read -r value; do
      [ -n "$value" ] || continue
      [ "$value" = "$QUOTED_CONFIG" ] && deny "Un --config tra apici non si può controllare, e potrebbe spostare la cartella di build: scrivilo senza apici, come --config chiave=valore."
      case "$value" in
        \"*|\'*) deny "$BUILD_DIR_MSG Scrivi il percorso senza apici." ;;
      esac
      if is_temp "$value" "$1"; then touch "$TEMP_DIR/info"; else deny "$BUILD_DIR_MSG"; fi
    done <<< "$(build_dir_values "$seg")"
  done <<< "$(segments "$2")"
}

# runs_cargo <comando>: il comando lancia cargo (o cross) in prima persona?
runs_cargo() {
  local seg
  while IFS= read -r seg; do
    words "$seg"
    case "${W[0]:-}" in cargo|cargo-*|cross) return 0 ;; esac
  done <<< "$(segments "$1")"
  return 1
}

# expire_temps_of <chat>: segna scadute le temporanee della chat, in ogni cartella del registro.
# Le toglie la pulizia staccata: cancellare qui migliaia di file farebbe tagliare SessionEnd.
expire_temps_of() {
  local ws b t d
  [ -f "$REG" ] || return 0
  while IFS=$'\t' read -r ws b t; do
    # una cartella vera con dentro cartelle vere: un collegamento porterebbe a toccare altrove
    [ -n "$b" ] && [ -d "$b/superzed-temp" ] && [ ! -L "$b/superzed-temp" ] || continue
    for d in "$b"/superzed-temp/*/; do
      [ -f "${d}info" ] && [ ! -L "${d%/}" ] && [ ! -L "${d}info" ] || continue
      [ "$(sed -n 1p "${d}info")" = "$1" ] && touch -t 200001010000 "${d}info"
    done
  done < "$REG"
}

hook_edit() {
  local input sid fp rel dir res
  input="$(cat)"
  sid="$(printf '%s' "$input" | jq -r '.session_id // ""')"
  fp="$(printf '%s' "$input" | jq -r '.tool_input.file_path // .tool_input.notebook_path // ""')"
  [ -n "$sid" ] && [ -n "$fp" ] || exit 0
  case "$fp" in /*) ;; *) fp="$(printf '%s' "$input" | jq -r '.cwd // ""')/$fp" ;; esac
  fp="$(real_dir "$(dirname "$fp")")/$(basename "$fp")"
  repo_of "$(dirname "$fp")" || exit 0
  [ "$OWN_LOCK" = 1 ] && exit 0
  in_main_checkout "$(dirname "$fp")" || exit 0
  case "$fp" in "$MAIN_ROOT"/*) ;; *) exit 0 ;; esac
  rel="${fp#"$MAIN_ROOT"/}"
  is_free "$rel" && exit 0
  dir="$(dirname "$rel")"
  res="edit:$dir"
  take "$res" "$sid" "modifiche in $dir" || deny "$(held_msg "$res")"
  exit 0
}

# segments <comando>: un comando semplice per riga, senza heredoc e senza il testo tra apici,
# così un messaggio di commit che cita «git add -A» o «cargo test» non conta
segments() {
  printf '%s' "$1" | perl -0777 -ne '
    s/<<-?[ \t]*(["\x27]?)(\w+)\1[^\n]*\n.*?\n[ \t]*\2[ \t]*(?=\n|$)/ /gs;
    s/\x27[^\x27]*\x27/\x27\x27/gs;
    s/"(?:\\.|[^"\\])*"/""/gs;
    print join("\n", split(/&&|\|\||[;&|()\n`{}]/, $_)), "\n";'
}

# words <segmento>: W = parole del comando, senza VAR=x e senza env/time/nice/command/sudo davanti
words() {
  local w0
  W=()
  read -ra W <<< "$1" || true
  while [ "${#W[@]}" -gt 0 ]; do
    w0="${W[0]}"
    case "$w0" in
      [A-Za-z_]*=*|env|time|nice|command|sudo|exec) W=("${W[@]:1}") ;;
      *) break ;;
    esac
  done
}

# git_parts: da W (che inizia con git) GSUB e GARGS, saltando le opzioni globali
git_parts() {
  local i=1 n="${#W[@]}"
  GSUB="" GARGS=()
  while [ "$i" -lt "$n" ]; do
    case "${W[$i]}" in
      -C|-c|--git-dir|--work-tree|--namespace|--exec-path) i=$((i + 2)) ;;
      -*) i=$((i + 1)) ;;
      *) GSUB="${W[$i]}"; i=$((i + 1)); break ;;
    esac
  done
  while [ "$i" -lt "$n" ]; do GARGS+=("${W[$i]}"); i=$((i + 1)); done
}

broad() { case "$1" in .|./|:/|:/*|'*'|':(top)'*|-A|--all) return 0 ;; esac; return 1; }

NO_WORKTREE_TAIL="a commit piccoli. Se il lavoro non può arrivare a pezzi, dillo all'owner prima di partire."

on_main() { if [ -n "$MAIN_BRANCH" ]; then printf 'su %s' "$MAIN_BRANCH"; else printf 'sul branch principale'; fi; }

no_worktree_msg() {
  printf 'Niente worktree nuovi: si lavora nel checkout principale %s, %s' "$(on_main)" "$NO_WORKTREE_TAIL"
}

# switch_reason <cwd>: il messaggio se il comando git in GSUB/GARGS porterebbe il checkout
# principale via dal branch principale (vuoto se non lo fa)
switch_reason() {
  local a cwd="$1" newb=0 detach=0 dashdash=0 target="" i=0 n="${#GARGS[@]}"
  while [ "$i" -lt "$n" ]; do
    a="${GARGS[$i]}"
    i=$((i + 1))
    if [ "$dashdash" = 1 ]; then continue; fi
    case "$a" in
      --) dashdash=1 ;;
      -b|-B|-c|-C|--orphan|--create|--force-create) newb=1; i=$((i + 1)) ;;
      -t|--track|--track=*|--guess) newb=1 ;;
      --detach|-d) detach=1 ;;
      -) target="-" ;;
      -*) ;;
      *) [ -z "$target" ] && target="$a" ;;
    esac
  done
  if [ "$newb" = 1 ]; then
    echo "Nel checkout principale non si aprono branch: si lavora $(on_main) a commit piccoli; se serve un branch dillo all'owner."
    return
  fi
  if [ "$detach" = 1 ]; then echo "Per guardare un commit usa git show o git diff, senza spostare il checkout principale."; return; fi
  [ -n "$target" ] && [ -n "$MAIN_BRANCH" ] || return
  [ "$target" = "$MAIN_BRANCH" ] && return
  if [ "$GSUB" = checkout ]; then
    # checkout <commit> -- <file> e checkout <file> rimettono file, non cambiano branch
    [ "$dashdash" = 1 ] && return
    if ! git -C "$MAIN_ROOT" show-ref --verify -q "refs/heads/$target" \
      && [ -z "$(git -C "$MAIN_ROOT" for-each-ref --count=1 "refs/remotes/*/$target")" ]; then
      [ -e "$cwd/$target" ] && return
      git -C "$MAIN_ROOT" rev-parse --verify -q "$target^{commit}" >/dev/null 2>&1 || return
    fi
  fi
  if [ "$target" = "-" ]; then
    echo "Il checkout principale resta su $MAIN_BRANCH: per tornarci usa git switch $MAIN_BRANCH."
  else
    echo "Il checkout principale resta su $MAIN_BRANCH."
  fi
}

# takes_others_files: il comando git in GSUB/GARGS prende o butta file che non sono suoi?
takes_others_files() {
  local a
  case "$GSUB" in
    stash) case "${GARGS[0]:-}" in list|show) return 1 ;; esac; return 0 ;;
    reset) for a in "${GARGS[@]+"${GARGS[@]}"}"; do [ "$a" = --hard ] && return 0; done ;;
    clean)
      for a in "${GARGS[@]+"${GARGS[@]}"}"; do
        case "$a" in --dry-run) return 1 ;; --*) ;; -*n*) return 1 ;; esac
      done
      return 0 ;;
    add|restore|checkout)
      for a in "${GARGS[@]+"${GARGS[@]}"}"; do
        case "$a" in -u|--update) [ "$GSUB" = add ] && return 0 ;; esac
        broad "$a" && return 0
      done ;;
    commit)
      for a in "${GARGS[@]+"${GARGS[@]}"}"; do
        case "$a" in --all) return 0 ;; --*) ;; -*a*) return 0 ;; esac
      done ;;
  esac
  return 1
}

effective_cwd() { # <cwd del hook> <comando>: la cartella su cui il comando lavora
  local c="$2" base="$1" p="" re_cdq re_cd re_gitc
  re_cdq='^[[:space:]]*cd[[:space:]]+"([^"]+)"[[:space:]]*(&&|;)'
  re_cd='^[[:space:]]*cd[[:space:]]+([^[:space:]&;"]+)[[:space:]]*(&&|;)'
  if [[ "$c" =~ $re_cdq ]]; then p="${BASH_REMATCH[1]}"
  elif [[ "$c" =~ $re_cd ]]; then p="${BASH_REMATCH[1]}"
  fi
  case "$p" in "") ;; "~") base="${HOME:-/}" ;; "~"/*) base="${HOME:-}/${p#"~"/}" ;; /*) base="$p" ;; *) base="$base/$p" ;; esac
  re_gitc='git[[:space:]]+-C[[:space:]]+("([^"]+)"|([^[:space:]&;|]+))'
  if [[ "$c" =~ $re_gitc ]]; then
    p="${BASH_REMATCH[2]}${BASH_REMATCH[3]}"
    case "$p" in "~"/*) base="${HOME:-}/${p#"~"/}" ;; /*) base="$p" ;; *) base="$base/$p" ;; esac
  fi
  real_dir "$base"
}

# run_matches <comando>: stampa gli indici dei lanci configurati che il comando fa partire
run_matches() {
  local seg line i
  while IFS= read -r seg; do
    words "$seg"
    [ "${#W[@]}" -gt 0 ] || continue
    line="${W[*]}"
    case " $line " in *" --help "*|*" --version "*) continue ;; esac
    i=0
    while [ "$i" -lt "${#RUN_RES[@]}" ]; do
      [[ "$line" =~ ${RUN_RE[$i]} ]] && echo "$i"
      i=$((i + 1))
    done
  done <<< "$(segments "$1")" | sort -u
}

hook_bash_pre() {
  local input sid cmd cwd main seg other why what waited i res mode bg in_repo
  input="$(cat)"
  sid="$(printf '%s' "$input" | jq -r '.session_id // ""')"
  cmd="$(printf '%s' "$input" | jq -r '.tool_input.command // ""')"
  cwd="$(printf '%s' "$input" | jq -r '.cwd // ""')"
  bg="$(printf '%s' "$input" | jq -r '.tool_input.run_in_background // false')"
  [ -n "$sid" ] && [ -n "$cmd" ] || exit 0
  cwd="$(effective_cwd "${cwd:-$PWD}" "$cmd")"
  in_repo=0
  repo_of "$cwd" && in_repo=1
  [ "$OFF" = 1 ] && exit 0

  guard_build_dirs "$cwd" "$cmd"

  # 0. Niente worktree nuovi, da qualunque cartella.
  while IFS= read -r seg; do
    words "$seg"
    [ "${#W[@]}" -gt 0 ] && [ "${W[0]}" = git ] || continue
    git_parts
    [ "$GSUB" = worktree ] && [ "${GARGS[0]:-}" = add ] && deny "$(no_worktree_msg)"
  done <<< "$(segments "$cmd")"

  [ "$in_repo" = 1 ] && [ "$OWN_LOCK" = 0 ] || exit 0

  if in_main_checkout "$cwd"; then
    other="$(others_editing "$sid")"
    while IFS= read -r seg; do
      words "$seg"
      [ "${#W[@]}" -gt 0 ] && [ "${W[0]}" = git ] || continue
      git_parts
      # 1. Il checkout principale resta sul branch principale.
      case "$GSUB" in
        switch|checkout)
          why="$(switch_reason "$cwd")"
          [ -n "$why" ] && deny "$why" ;;
      esac
      # 2. Niente comandi che prendono o buttano i file di un'altra chat che lavora qui.
      if [ -n "$other" ] && takes_others_files; then
        deny "Un'altra chat ha modifiche in corso in questo checkout: $(held_msg "$other"). Niente stash, reset --hard, clean, restore o checkout di tutto, add -A/. o commit -a finché non ha finito: si committano solo i propri file, per percorso."
      fi
    done <<< "$(segments "$cmd")"
  fi

  # 3. Lanci pesanti: uno alla volta per repo. Un lancio in background libererebbe il lock
  # subito (PostToolUse arriva alla partenza): non lo prende.
  [ "$bg" = true ] && exit 0
  for i in $(run_matches "$cmd"); do
    res="${RUN_RES[$i]}" mode="${RUN_MODE[$i]}"
    what="$(printf '%s' "$cmd" | tr '\n' ' ' | cut -c1-80)"
    waited=0
    until take "$res" "$sid" "$what"; do
      if [ "$mode" != "coda" ] || [ "$waited" -ge "$WAIT_RUN" ]; then deny "$(held_msg "$res")"; fi
      sleep 5; waited=$((waited + 5))
    done
  done
  exit 0
}

# a comando finito (anche fallito) si lasciano solo i lanci che QUESTO comando ha preso:
# un git status in parallelo non libera la coda di un cargo test ancora in corso
hook_bash_post() {
  local input sid cmd cwd i in_repo
  input="$(cat)"
  sid="$(printf '%s' "$input" | jq -r '.session_id // ""')"
  cmd="$(printf '%s' "$input" | jq -r '.tool_input.command // ""')"
  cwd="$(printf '%s' "$input" | jq -r '.cwd // ""')"
  [ -n "$sid" ] && [ -n "$cmd" ] || exit 0
  cwd="$(effective_cwd "${cwd:-$PWD}" "$cmd")"
  in_repo=0
  repo_of "$cwd" && in_repo=1
  [ "$OFF" = 1 ] && exit 0
  if runs_cargo "$cmd"; then register_workspace "$cwd" || true; fi
  [ "$in_repo" = 1 ] && [ "$OWN_LOCK" = 0 ] || exit 0
  for i in $(run_matches "$cmd"); do
    release "${RUN_RES[$i]}" "$sid" || true
  done
  exit 0
}

hook_session_start() {
  local input cwd branch
  input="$(cat)"
  cwd="$(printf '%s' "$input" | jq -r '.cwd // ""' 2>/dev/null)"
  repo_of "${cwd:-$PWD}" || exit 0
  [ "$OWN_LOCK" = 1 ] && exit 0
  [ -n "$MAIN_BRANCH" ] || exit 0
  branch="$(git -C "$MAIN_ROOT" branch --show-current 2>/dev/null)"
  if [ "$branch" != "$MAIN_BRANCH" ]; then
    echo "ATTENZIONE (superzed-lock): il checkout principale ${MAIN_ROOT} è su «${branch:-HEAD staccato}», non su «${MAIN_BRANCH}». Prima di toccare file dillo all'owner: si rischia di lavorare su codice vecchio."
  fi
  exit 0
}

# build_clean [--stacca|--elenco]: lancia la pulizia sulla data dir
build_clean() {
  [ -f "$DATA/bin/superzed-build-clean" ] && command -v perl >/dev/null 2>&1 || return 0
  perl "$DATA/bin/superzed-build-clean" "$@" "$DATA"
}

hook_session_end() {
  local input sid cwd in_repo
  input="$(cat)"
  sid="$(printf '%s' "$input" | jq -r '.session_id // ""' 2>/dev/null)"
  cwd="$(printf '%s' "$input" | jq -r '.cwd // ""' 2>/dev/null)"
  [ -n "$sid" ] || exit 0
  in_repo=0
  repo_of "${cwd:-$PWD}" && in_repo=1
  # i lock per primi: se SessionEnd viene tagliato, almeno quelli non restano
  if [ "$in_repo" = 1 ] && [ "$OWN_LOCK" = 0 ] && [ "$OFF" = 0 ]; then release_all "$sid"; fi
  expire_temps_of "$sid"
  [ "$OFF" = 1 ] && exit 0
  # staccata: SessionEnd ha poco tempo e la pulizia può durare minuti
  build_clean --stacca </dev/null >/dev/null 2>&1
  exit 0
}

# Claude Code chiama questo hook AL POSTO della sua creazione del worktree: non può farsi da
# parte, quindi rifiuta sempre (anche senza jq, fuori da git e con `off`).
hook_worktree_create() {
  cat >/dev/null 2>&1
  MAIN_BRANCH=""
  no_worktree_msg >&2
  echo >&2
  exit 2
}

need_me() { [ -n "$ME" ] || { echo "superzed-lock: manca l'id della chat (CLAUDE_CODE_SESSION_ID o SUPERZED_LOCK_OWNER)" >&2; exit 2; }; }

build_temp() {
  local why="${1:-}" base n=1 d
  need_me
  [ -n "$why" ] || { echo "uso: superzed-lock build temp \"<perché>\"" >&2; exit 2; }
  register_workspace "$(real_dir "$PWD")" || { echo "superzed-lock: $PWD non è un workspace cargo" >&2; exit 1; }
  case "$WS_BUILD" in
    *[[:space:]]*) echo "superzed-lock: la cartella di build ha spazi nel percorso ($WS_BUILD): una temporanea lì non si può scrivere in un comando" >&2; exit 1 ;;
  esac
  # cargo scrive CACHEDIR.TAG solo quando crea lui la cartella: se la creiamo noi prima della
  # prima build, senza il tag la pulizia non la riconoscerebbe mai come cartella di cargo
  if [ ! -d "$WS_BUILD" ]; then
    mkdir -p "$WS_BUILD" || exit 1
    printf 'Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by superzed-lock for cargo.\n# For information about cache directory tags see https://bford.info/cachedir/\n' > "$WS_BUILD/CACHEDIR.TAG"
  fi
  base="$WS_BUILD/superzed-temp"
  [ ! -L "$base" ] && mkdir -p "$base" || { echo "superzed-lock: $base non è una cartella usabile" >&2; exit 1; }
  while ! mkdir "$base/$(short "$ME")-$n" 2>/dev/null; do
    n=$((n + 1))
    [ "$n" -le 99 ] || { echo "superzed-lock: troppe cartelle temporanee in $base" >&2; exit 1; }
  done
  d="$base/$(short "$ME")-$n"
  printf '%s\n%s\n%s\n' "$ME" "$(date +%s)" "$why" > "$d/info"
  echo "Cartella: $d"
  echo "Prefisso: CARGO_TARGET_DIR=$d CARGO_BUILD_BUILD_DIR=$d"
  echo "A fine lavoro: superzed-lock build lascia $d"
}

build_leave() {
  local owner
  need_me
  [ -n "${1:-}" ] || { echo "uso: superzed-lock build lascia <percorso> [--forza]" >&2; exit 2; }
  is_temp "$1" "$PWD" || { echo "superzed-lock: $1 non è una cartella temporanea registrata" >&2; exit 1; }
  owner="$(sed -n 1p "$TEMP_DIR/info")"
  if [ "$owner" != "$ME" ] && [ "${2:-}" != "--forza" ]; then
    echo "Non è tua: è della chat $(short "$owner") ($(sed -n 3p "$TEMP_DIR/info")). Se quella chat è chiusa: superzed-lock build lascia $1 --forza" >&2
    exit 1
  fi
  rm -rf "$TEMP_DIR"
  echo "Lasciata: $TEMP_DIR"
}

build_cmd() {
  case "${1:-}" in
    temp) build_temp "${2:-}" ;;
    lascia) build_leave "${2:-}" "${3:-}" ;;
    elenco) build_clean --elenco ;;
    pulisci) build_clean ;;
    *) echo "uso: superzed-lock build temp \"<perché>\" | lascia <percorso> [--forza] | elenco | pulisci" >&2; exit 2 ;;
  esac
}

case "${1:-elenco}" in
  hook-worktree-create) hook_worktree_create ;;
  hook-*)
    # una guardia rotta non ferma il lavoro
    if ! command -v jq >/dev/null 2>&1 || ! command -v perl >/dev/null 2>&1; then cat >/dev/null 2>&1; exit 0; fi
    case "$1" in
      hook-edit) hook_edit ;;
      hook-bash-pre) hook_bash_pre ;;
      hook-bash-post) hook_bash_post ;;
      hook-session-start) hook_session_start ;;
      hook-session-end) hook_session_end ;;
      *) cat >/dev/null 2>&1; exit 0 ;;
    esac ;;
  -h|--help|help) sed -n '2,/^set -u/p' "$0" | sed -e '$d' -e 's/^# \{0,1\}//' ;;
  build) build_cmd "${@:2}" ;;
  *)
    repo_of "$PWD" && [ "$OWN_LOCK" = 0 ] || { echo "superzed-lock: non è un repo git con i lock attivi"; exit 0; }
    case "$1" in
      elenco) out="$(list)"; [ -n "$out" ] && echo "$out" || echo "Nessun lock." ;;
      prendi)
        need_me; [ -n "${2:-}" ] || { echo "uso: superzed-lock prendi <risorsa> \"<cosa>\"" >&2; exit 2; }
        if take "$2" "$ME" "${3:-senza descrizione}"; then echo "Preso: $2"; else held_msg "$2"; echo; exit 1; fi ;;
      lascia)
        need_me; [ -n "${2:-}" ] || { echo "uso: superzed-lock lascia <risorsa> [--forza]" >&2; exit 2; }
        if release "$2" "$ME" "${3:-}"; then echo "Lasciato: $2"; else echo "Non è tuo: $(held_msg "$2")"; exit 1; fi ;;
      lascia-tutti) need_me; release_all "$ME"; echo "Lasciati i lock della chat $(short "$ME")." ;;
      *) echo "superzed-lock: comando sconosciuto: $1 (superzed-lock --help)" >&2; exit 2 ;;
    esac ;;
esac
