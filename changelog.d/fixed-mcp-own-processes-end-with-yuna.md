- A `yuna mcp` killed by SIGKILL no longer leaves its seats' accessibility buses' `dbus-daemon`
  running, nor its Xwayland: each ends with Yuna however Yuna ends. Neither keeps Yuna's ambient
  capabilities, and neither gets a signal sent to Yuna's process group, which Yuna's stop ends in
  its order (ADR-0174).
