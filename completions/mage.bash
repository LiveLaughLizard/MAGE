# Source this file in Bash to complete local Assist commands.
_mage_assist_complete() {
    COMPREPLY=()
    if (( COMP_CWORD == 1 )); then
        [[ assist == "${COMP_WORDS[1]}"* ]] && COMPREPLY=(assist)
        return 0
    fi
    [[ ${COMP_WORDS[1]} == assist ]] || return 0

    local i word prefix='' candidate
    for ((i=2; i<COMP_CWORD; i++)); do
        word=${COMP_WORDS[i]}
        case $word in
            --json|--ndjson|--control|--dry-run|--lines|--complete|--) continue ;;
            list|show|follow|portal) prefix="$word " ;;
            *) return 0 ;; # Never pass request arguments to the completer.
        esac
    done
    while IFS= read -r candidate; do
        COMPREPLY+=("${candidate#"$prefix"}")
    done < <(command mage assist --complete "$prefix${COMP_WORDS[COMP_CWORD]}")
}
complete -F _mage_assist_complete mage
