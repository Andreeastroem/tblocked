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
#
# Commands arrive through the _tb_submit widget, bound to the private key ESC [ 6973 ~:
# it loads $TBLOCKED_RUNTIME/cmd into the buffer and accepts it (byte-exact, multi-line,
# no paste magic, and the command lands in the user's normal history).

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

_tb_names() {
  builtin emulate -L zsh
  builtin print -rl -- ${(k)aliases} ${(k)functions:#_*} ${(k)builtins} ${(k)reswords} \
    >| "$TBLOCKED_RUNTIME/names" 2>/dev/null && _tb_osc "6973;names"
}

# First prompt: .zshrc has run, so keymaps and other hooks are final.
_tb_init() {
  precmd_functions=(${precmd_functions:#_tb_init})
  builtin zle -N _tb_submit
  builtin local m
  for m in emacs viins vicmd; do
    builtin bindkey -M $m '\e[6973~' _tb_submit
  done
  [[ -z $TBLOCKED_RUNTIME ]] || _tb_names
  [[ -z $HISTFILE ]] || _tb_osc "6973;histfile;$HISTFILE"
  preexec_functions=(${preexec_functions:#_tb_preexec} _tb_preexec)
  precmd_functions=(${precmd_functions:#_tb_precmd} _tb_precmd)
  _tb_precmd
}

builtin typeset -ga precmd_functions preexec_functions
precmd_functions+=(_tb_init)
