# A login shell may already have run the user's shellenv. Standalone interactive
# shells also load this fragment, but don't read .zprofile.
if [[ -z "${HOMEBREW_PREFIX:-}" ]]; then
  typeset -U path PATH
  () {
    local brew_bin
    if [[ -x /opt/homebrew/bin/brew ]]; then
      brew_bin=/opt/homebrew/bin/brew
    elif [[ -x /usr/local/bin/brew ]]; then
      brew_bin=/usr/local/bin/brew
    else
      return 0
    fi

    # shellenv emits nothing when bin and sbin already lead PATH. Give only the
    # child a system-first PATH so it still emits the missing environment.
    eval "$(PATH="/usr/bin:/bin:$PATH" "$brew_bin" shellenv zsh)"
  }
fi

if [[ -n "${HOMEBREW_PREFIX:-}" && -d "$HOMEBREW_PREFIX/share/zsh/site-functions" ]]; then
  typeset -U fpath
  fpath=("$HOMEBREW_PREFIX/share/zsh/site-functions" $fpath)
fi
