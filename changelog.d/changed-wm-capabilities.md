- New windows are told Yuna fullscreens and maximises them (`xdg_toplevel.wm_capabilities`), no
  longer that it minimises them nor has a window menu: clients that read the list, GTK 4 and
  Chromium among them, hide those two controls. Minimising is listed again once the shell shows
  minimised windows (ADR-0173).
