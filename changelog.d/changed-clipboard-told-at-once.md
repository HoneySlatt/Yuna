- A Wayland program that makes its clipboard object (`wl_data_device`, primary selection or data
  control) after its window took the keyboard is offered the clipboard at once, not at its window's
  next focus; a selection that did not change is not announced again.
- A client's clipboard objects are bounded to 8, all kinds together, and the MIME types a copy or a
  drag offers to 256 and 16 KiB in all: what is past them is left out, and the client goes on (ADR-0131).
- A copy that another replaced can no longer be made the clipboard again by setting the same source:
  it is told `cancelled`, and its program makes a new one, as the protocols ask.
