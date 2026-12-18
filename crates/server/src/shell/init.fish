set -l startup (string split \n -- "$KADE_AGENT")
set -e KADE_AGENT
if cd "$startup[1]"
    command $startup[2..]
end
