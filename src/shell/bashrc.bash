# alphaterm shell integration for bash.
# Loaded with `bash --rcfile <this file>`: it sources your normal ~/.bashrc first, then adds
# OSC 133 command marks (for command blocks) and OSC 7 working-directory reports.

if [[ -f ~/.bashrc ]]; then
    builtin source ~/.bashrc
fi

if [[ $- == *i* && -z "${__alphaterm_integrated:-}" ]]; then
    __alphaterm_integrated=1
    __alphaterm_ran=0

    __alphaterm_urlencode() {
        local LC_ALL=C s="$1" out="" c i
        if [[ "$s" != *[^a-zA-Z0-9/._~-]* ]]; then
            builtin printf '%s' "$s"
            return
        fi
        for (( i = 0; i < ${#s}; i++ )); do
            c="${s:i:1}"
            case "$c" in
                [a-zA-Z0-9/._~-]) out+="$c" ;;
                *) builtin printf -v c '%%%02X' "'$c"; out+="$c" ;;
            esac
        done
        builtin printf '%s' "$out"
    }

    # Runs first in PROMPT_COMMAND: report the exit status of the last command and the cwd.
    __alphaterm_precmd() {
        local ret=$?
        if [[ "$__alphaterm_ran" == 1 ]]; then
            builtin printf '\e]133;D;%s\a' "$ret"
            __alphaterm_ran=0
        fi
        builtin printf '\e]7;file://%s%s\a' "${HOSTNAME:-localhost}" "$(__alphaterm_urlencode "$PWD")"
        return $ret
    }

    # Runs last in PROMPT_COMMAND: mark the prompt start, and end PS1 with the prompt-end mark
    # (re-added if another prompt tool such as starship rebuilt PS1). The start mark is printed
    # here rather than in PS1 so it comes before readline's own prefixes (show-mode-in-prompt).
    __alphaterm_decorate() {
        local ret=$?
        if [[ "$PS1" != *'133;B'* ]]; then
            PS1="$PS1"'\[\e]133;B\a\]'
        fi
        builtin printf '\e]133;A\a'
        return $ret
    }

    # Folder-panel navigation without a visible command: alphaterm writes the target folder to
    # a file and presses a key bound here, then sends an empty Enter so a fresh prompt is drawn.
    __alphaterm_silent_cd() {
        local file="${XDG_RUNTIME_DIR:-/tmp}/alphaterm/cd-$$" dir
        [[ -r "$file" ]] || return
        dir="$(<"$file")"
        command rm -f -- "$file"
        builtin cd -- "$dir" 2>/dev/null
    }
    builtin bind -m emacs -x '"\e[9999~": __alphaterm_silent_cd' 2>/dev/null
    builtin bind -m vi-insert -x '"\e[9999~": __alphaterm_silent_cd' 2>/dev/null

    # PS0 is printed after a command line is read, right before it runs. The arithmetic
    # assignment rides inside the (invisible) OSC so that nothing gets printed.
    PS0="${PS0:-}"'\e]133;C;$((__alphaterm_ran=1))\a'

    if [[ "$(builtin declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
        PROMPT_COMMAND=(__alphaterm_precmd "${PROMPT_COMMAND[@]}" __alphaterm_decorate)
    else
        PROMPT_COMMAND="__alphaterm_precmd${PROMPT_COMMAND:+; $PROMPT_COMMAND}; __alphaterm_decorate"
    fi
fi
