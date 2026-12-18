let startup = ($env.KADE_AGENT | lines)
hide-env KADE_AGENT
cd $startup.0
run-external $startup.1 ...($startup | skip 2)
