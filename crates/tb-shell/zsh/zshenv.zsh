# tblocked shell bootstrap (ARCHITECTURE §6.1). Installed as .zshenv in tblocked's own
# ZDOTDIR; zsh reads it because tblocked started zsh with ZDOTDIR pointing here.
#
# It puts the user's ZDOTDIR back first, so every later startup file (.zprofile, .zshrc,
# .zlogin) and every nested zsh are the user's own, untouched. Then it runs the user's
# .zshenv and, for interactive shells, loads the integration.

if [[ -n "${TBLOCKED_USER_ZDOTDIR+X}" ]]; then
  builtin export ZDOTDIR="$TBLOCKED_USER_ZDOTDIR"
  builtin unset TBLOCKED_USER_ZDOTDIR
else
  builtin unset ZDOTDIR
fi

{
  builtin typeset _tb_file="${ZDOTDIR-$HOME}/.zshenv"
  [[ ! -r "$_tb_file" ]] || builtin source -- "$_tb_file"
} always {
  if [[ -o interactive && -n "$TBLOCKED_SHELL_DIR" ]]; then
    builtin source -- "$TBLOCKED_SHELL_DIR/tblocked.zsh"
  fi
  builtin unset _tb_file
}
