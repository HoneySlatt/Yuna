# 0212. One repository for Yuna, a part for each role; a repository for what lives without it

- Status: Accepted
- Date: 2026-12-25

## Context

The owner likes how [Hyprland's organisation](https://github.com/hyprwm) is laid out: some fifty
repositories, one for each program or library, each with one clear role. Asked on 2026-12-25 what
they liked in it, the clarity or tools installed and replaced one by one, the owner answered: the
clarity.

Yuna's code is already cut that way inside one repository: twelve crates, whose dependencies a
script checks ([ADR-0151](0151-the-crate-map-checked-by-rustc-and-a-script-yuna-transitional.md),
[ADR-0159](0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)). A visitor
did not see it: no crate had a README, and Yuna's own listed six of the twelve. The interface
framework and the shell, uwui and Hollow, have their own repositories.

## Decision

- **What lives without Yuna has a repository of its own**: a program or a library that others can
  use alone, or that has its own releases. Today, uwui, Hollow and the fork of Smithay.
- **What is only a piece of Yuna stays in Yuna's repository**, as a crate with one role,
  `yuna-portal` included ([ADR-0107](0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)).
- **Each part says its role where a visitor lands**: every crate has a short README, its role in a
  few plain sentences, then links to its contracts and to the architecture. Yuna's README holds the
  map of all of them, and names the repositories beside it. A crate is added with its README and its
  line in the map.
- **After Stage 2a, a crate may move to a repository of its own**, when its interface no longer
  changes and someone uses it without Yuna. Each move is put to the owner.

ADR-0107 stands: the wallpaper, idle and the night light are Yuna's.

## Alternatives considered

- **A repository for each part, as Hyprland does**: each with its own issues, releases and users.
  But a change across three crates would be three commits in three repositories, released in order,
  where it is one commit tested whole; and the parts must be kept at versions that agree. The
  crates' boundaries still move until Smithay is gone (M2.19).
- **Tools apart for the wallpaper, idle and the night light**: replaceable one by one; weighed and
  rejected in ADR-0107, and not what the owner is after.

## Consequences

- Twelve short READMEs to keep true. They state a role, never a contract or a figure, whose home
  stays the crate's documentation.
- Nothing checks yet that a crate has its README and its line in the map; the review does.

## Validation and reconsideration

Reviewed reasoning; Hyprland's organisation was read on 2026-12-25, not its users' experience.
Proposed again after Stage 2a, for a crate that another project asks to use.
