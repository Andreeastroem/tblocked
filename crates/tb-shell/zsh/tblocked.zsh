# tblocked shell integration (ARCHITECTURE §6.2–6.4). Sourced once per interactive zsh,
# from tblocked's .zshenv, before the user's .zshrc. The hooks are installed at the first
# prompt, after .zshrc, so they run last (after prompt themes such as p10k or starship).
#
# What the host sees (OSC sequences, BEL-terminated):
#   6973;hello;1        integration loaded (sent right away)
#   133;D;<status>      a command finished
#   7;file://host/cwd   current directory, every prompt
#   6973;path;<PATH>    PATH, when it changed
#   6973;names          alias/function/builtin names written to $TBLOCKED_RUNTIME/names
#   133;A / 133;B       prompt start / input start
#   133;C               a command starts (preexec)
#   6973;cont           zsh wants a continuation line (an incomplete command)
#   6973;cmp;<seq>      completion candidates are in $TBLOCKED_RUNTIME/cmpout
#
# Commands arrive through the _tb_submit widget, bound to the private key ESC [ 6973 ~:
# it loads $TBLOCKED_RUNTIME/cmd into the buffer and accepts it (byte-exact, multi-line,
# no paste magic, and the command lands in the user's normal history).
#
# Argument completion (ARCHITECTURE §8) goes through _tb_complete, bound to ESC [ 6974 ~:
# it loads "<seq>\n<cursor>\n<buffer>" from $TBLOCKED_RUNTIME/cmp, runs the user's own
# completion system with compadd wrapped to collect candidates instead of adding them
# (the technique fzf-tab uses), restores the buffer and writes the candidates back.

[[ -n "$_tb_loaded" ]] && builtin return 0
builtin typeset -g _tb_loaded=1 _tb_running= _tb_path=

_tb_osc() { builtin print -rn -- $'\e]'"$1"$'\a'; }

_tb_osc "6973;hello;1"

# OSC 7 with the path percent-encoded.
_tb_cwd() {
  builtin emulate -L zsh
  builtin local LC_ALL=C s=$PWD out= c hex i
  for (( i = 1; i <= $#s; i++ )); do
    c=$s[i]
    if [[ $c == [-/._~A-Za-z0-9] ]]; then
      out+=$c
    else
      builtin printf -v hex '%%%02X' "'$c"
      out+=$hex
    fi
  done
  _tb_osc "7;file://${HOST}${out}"
}

_tb_precmd() {
  builtin local ret=$?
  if [[ -n $_tb_running ]]; then
    _tb_osc "133;D;$ret"
    _tb_running=
  fi
  _tb_cwd
  if [[ $PATH != $_tb_path ]]; then
    _tb_path=$PATH
    _tb_osc "6973;path;$PATH"
  fi
  _tb_osc "133;A"
  # tblocked draws its own prompt; zsh's stays empty (§6.3).
  PS1=$'%{\e]133;B\a%}' RPS1= RPROMPT=
  PS2=$'%{\e]6973;cont\a%}'
  # Stay last, so themes that hook in later don't redraw over us.
  if [[ ${precmd_functions[-1]} != _tb_precmd ]]; then
    precmd_functions=(${precmd_functions:#_tb_precmd} _tb_precmd)
  fi
}

_tb_preexec() {
  _tb_running=1
  _tb_osc "133;C"
}

_tb_submit() {
  BUFFER="$(<"$TBLOCKED_RUNTIME/cmd")"
  CURSOR=$#BUFFER
  zle .accept-line
}

# compadd stand-in while _tb_complete runs: record the matches, add nothing (so no menu,
# listing or insertion happens). Queries (-O/-A/-D) pass through untouched.
_tb_compadd() {
  builtin local -a _P _p _S _d _Q _O _hits _disp
  builtin zparseopts -E P:=_P p:=_p S:=_S d:=_d Q=_Q O:=_O A:=_O D:=_O 2>/dev/null
  if (( $#_O )); then
    builtin compadd "$@"
    return
  fi
  builtin compadd -A _hits "$@" 2>/dev/null
  (( $#_hits )) || return 1
  (( $#_d )) && _disp=("${(@P)_d[2]}")
  _tb_ipre=$IPREFIX
  builtin local i h suffix=
  (( $#_S )) && suffix="S:${_S[2]}"
  for (( i = 1; i <= $#_hits; i++ )); do
    h="${_P[2]}${_p[2]}${_hits[i]}"
    (( $#_Q )) || h=${(q)h}
    [[ $h == *[$'\t\n']* ]] && continue
    _tb_cands+=("$h"$'\t'"${${_disp[i]}//[$'\t\n']/ }"$'\t'"$suffix")
  done
  return 0
}

_tb_complete() {
  builtin local req seq cur buf obuf=$BUFFER ocur=$CURSOR
  req="$(<"$TBLOCKED_RUNTIME/cmp")" || return 0
  seq=${req%%$'\n'*}; req=${req#*$'\n'}
  cur=${req%%$'\n'*}; buf=${req#*$'\n'}
  # (Never `builtin typeset -ga x=()`: with `builtin` the `()` defines a function.)
  builtin typeset -ga _tb_cands
  builtin typeset -g _tb_ipre
  _tb_cands=() _tb_ipre=
  BUFFER=$buf CURSOR=$cur
  {
    functions[compadd]=$functions[_tb_compadd]
    zle complete-word 2>/dev/null
  } always {
    builtin unfunction compadd 2>/dev/null
  }
  BUFFER=$obuf CURSOR=$ocur
  {
    builtin print -r -- "$seq"
    builtin print -r -- "$_tb_ipre"
    (( $#_tb_cands )) && builtin print -rl -- "${_tb_cands[@]}"
  } >| "$TBLOCKED_RUNTIME/cmpout" 2>/dev/null
  # (The host reads the file only after the OSC below, so no temp file and no `mv`.)
  _tb_cands=()
  _tb_osc "6973;cmp;$seq"
}

_tb_names() {
  builtin emulate -L zsh
  builtin print -rl -- ${(k)aliases} ${(k)functions:#_*} ${(k)builtins} ${(k)reswords} \
    >| "$TBLOCKED_RUNTIME/names" 2>/dev/null && _tb_osc "6973;names"
}

# First prompt: .zshrc has run, so keymaps and other hooks are final.
_tb_init() {
  precmd_functions=(${precmd_functions:#_tb_init})
  builtin zle -N _tb_submit
  builtin zle -N _tb_complete
  builtin local m
  for m in emacs viins vicmd; do
    builtin bindkey -M $m '\e[6973~' _tb_submit
    builtin bindkey -M $m '\e[6974~' _tb_complete
  done
  [[ -z $TBLOCKED_RUNTIME ]] || _tb_names
  [[ -z $HISTFILE ]] || _tb_osc "6973;histfile;$HISTFILE"
  preexec_functions=(${preexec_functions:#_tb_preexec} _tb_preexec)
  precmd_functions=(${precmd_functions:#_tb_precmd} _tb_precmd)
  _tb_precmd
}

builtin typeset -ga precmd_functions preexec_functions
precmd_functions+=(_tb_init)
