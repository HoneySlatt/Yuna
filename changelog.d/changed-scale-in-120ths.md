- An output's scale is held in 120ths, as clients hear it through `wp_fractional_scale_v1`: a
  scale asked by `yuna --headless --output`, `yuna mcp`'s `outputs` or the IPC socket's output
  commands is taken at its nearest 120th, and the output then reports the scale taken (1.33 is
  taken and reported as 1.3333333333333333, 160/120), so that a client and Yuna agree on each
  window's size in pixels. Scales 1, 1.25, 1.5 and 2 are exact, as before; the bounds stay 0.25
  to 8. The socket's protocol revision is 2 (ADR-0187).
