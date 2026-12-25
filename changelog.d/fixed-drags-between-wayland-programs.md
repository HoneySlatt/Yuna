- A drag between Wayland programs tells its source each type its target accepts (`target`), and is
  cancelled when it is dropped on a program that cannot take it, or whose target goes before it
  finishes: its source no longer waits for an end that never comes.
- A drag starts only from the program whose window was pressed: another could name that press, and
  drop its own text where the user released the button.
- A drag from an older Wayland program (`wl_data_device_manager` 1 or 2) onto a newer one is a copy,
  where it was always refused; one released on a target that accepted no type is cancelled; and one
  that a program keeps to itself is no longer told to the others.
