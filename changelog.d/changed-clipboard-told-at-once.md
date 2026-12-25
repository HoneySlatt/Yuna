- A Wayland program that makes its clipboard object (`wl_data_device`, primary selection or data
  control) after its window took the keyboard is offered the clipboard at once, not at its window's
  next focus; a selection that did not change is not announced again.
- A client's clipboard objects of one kind are bounded to 32, and the MIME types a copy or a drag
  offers to 256 and 64 KiB in all: what is past them is left out, and the client goes on (ADR-0131).
