# Runs the command given as arguments and ends it when the calling process disappears.
#
# The caller holds the other end of standard input. It writes nothing there; the end of the stream
# means that it has exited or crashed. This shell leads the process group it kills.
exec 3<&0 </dev/null
"$@" 3<&- &
tool=$!
{ read -r _ <&3; kill -KILL 0; } >/dev/null 2>&1 &
watch=$!
exec 3<&-
wait "$tool"
code=$?
kill -KILL "$watch" 2>/dev/null
exit "$code"
