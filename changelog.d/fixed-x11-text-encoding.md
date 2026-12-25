- Accents survive a copy or a drag between Wayland and the X11 programs that know `STRING` alone,
  which is Latin-1: Yuna converts it both ways. Wayland's `text/plain` is read from an X11
  program's UTF-8 when it has it.
- A program that offers ever new MIME types no longer grows Xwayland's memory without end: 4,096
  are made known to X11 at most (`MAX_X11_MIME_ATOMS`).
