---
name: app-ui-design
description: How to design and build the interface of an application - what goes on the screen and where, when to use a panel, menu, dialog or inline editing, custom title bars, context menus and settings, and how to build it with consistent states, spacing, colours, messages and light/dark themes. Use it whenever someone wants to create, extend, rearrange, review or fix the UI of an app or tool (desktop, web app, admin panel, internal tool), asks where a button, setting or view should go, says a screen looks cluttered, ugly, empty or inconsistent, or adds a feature that needs any new control, even if they only say "add an option for X" and never mention design. Also for Polish requests such as "zrób UI", "zaprojektuj ekran", "rozkład", "układ", "wygląd aplikacji", "gdzie dać ten przycisk", "menu kontekstowe", "ustawienia", "popraw wygląd". Includes the layout, tokens and component map of Shive, the app it is derived from. Not for marketing pages, game HUDs or charts.
---

# Designing the interface of an app

A good app screen feels obvious. The thing being worked on fills it, the next action is where the eye already is, and everything else is out of the way until it is wanted. That comes from decisions about *place*, made before any decision about look. So work in this order: purpose, place, states, look. A screen whose places are wrong cannot be saved by nicer colours.

When sources disagree, the earlier one wins:

1. what the user asked for,
2. the design document, theme file and components of the project,
3. the conventions of the platform,
4. the defaults of this skill.

## Reference files

| Read | When |
| --- | --- |
| [references/layout.md](references/layout.md) | A new screen or view, a rearrangement, or the question where something belongs |
| [references/interaction.md](references/interaction.md) | Any control, menu, dialog, form, message, deletion, drag or loading state |
| [references/own-parts.md](references/own-parts.md) | A title bar or window frame, tabs in it, a menu, context menu, settings, drop-down list or tooltip that the app draws itself; with pictures and code from Shive |
| [references/look.md](references/look.md) | Colours, type, spacing, icons, motion, dark theme; also when a project has no theme yet |
| [references/shive.md](references/shive.md) | Work in the Shive repository, or a worked example of a finished app is needed |

`scripts/contrast.py` computes the contrast of text on a surface, hover and selection included. Use it instead of judging by eye.

## How much of this to do

- **One control in an existing screen:** steps 1, 3, 6, 7 and 8. Say in a sentence where it goes and why, then build it.
- **A new screen or a rearrangement:** all steps. Show the brief from step 4 before writing code if the user is there to answer; otherwise decide, build and give the reasons.
- **A review:** look at the running screen first, then go through steps 2 to 6 as questions and the list at the end. Report what costs the user time or causes mistakes before what is only untidy.

## 1. Learn what exists

Look for a design document (`DESIGN.md`, `docs/ui.md`), a theme or token file, shared components, and the screens next to the one being changed. Open the app or its screenshots. Reuse the control that exists, even if a new one would be slightly better, because a second way to do the same thing has to be learned by every user and maintained by every developer.

## 2. Say what the screen is for

Answer these in one line each. If you cannot, the layout will be a guess:

- **Who** sits in front of it, and what did they do a moment before?
- **Main object:** the one thing they look at and work on (a task, an invoice, a conversation).
- **Main action:** what they do with it most often. How many steps does it take?
- **What they decide here,** and which facts they need in view while deciding.
- **What finishes the work,** and where do they go next?

Use real nouns of the user's world. An answer such as "manage data" means the question is still open.

## 3. Give everything a place by how often it is needed

List every action and piece of information, estimate how often it is used, and let that decide how far away it is:

| Needed | Place |
| --- | --- |
| All the time | Visible, in the main area, no click |
| Several times per session | Visible control, one click, plus a shortcut |
| For the selected object | In the panel or view of that object |
| Now and then | Menu, or context menu of the object |
| Rarely, such as settings | Last row of a menu, opening a dialog |
| Almost never and destructive | Away from everything else, marked, with confirmation |
| Never by this user | Leave it out |

The last row is the most valuable one. Before adding an option, ask whether the app can decide by itself. An option costs everyone who sees it, for the benefit of the few who change it.

## 4. Choose a skeleton and draw it

Pick from the skeletons in [layout.md](references/layout.md) and write a brief like this one:

```
Purpose:  the owner sees what is going on and accepts or returns finished work
Object:   task            Main action: add a task (one click or Ctrl+N, title, Enter)
+--------------------------------------------------------------+
| logo  project v | All  area  area  +        [search]   _ [] x|  where am I, what do I see
+-------------------------------------------+------------------+
| To do     In progress  To review   Done   | area        # x  |
| [+ New]   [card]       [card]             | Title            |
| [card]                                    | [Accept] [Back]  |  the selected object;
| [card]                                    | outcome, text,   |  the project when nothing
|                                           | notes            |  is selected
+-------------------------------------------+------------------+
Stretches: the board. Fixed: bar 52, panel 380. Scrolls: each column, the panel.
Rarely:    settings, archive -> project menu
Rejected:  details in a dialog - hides the board, and going through tasks takes two clicks each
```

Consider at least two skeletons for a new screen and keep the reason why one lost. That reason stops the next person from trying it again.

Check the drawing:

- Every region answers one question. If it takes "and" to describe a region, split it or move something out.
- One region stretches, the others have a fixed size. Two stretching regions fight for the width.
- What belongs together is close, and what differs is apart. Distance does the grouping, lines and boxes only help where distance is not enough.
- The eye meets things in the order in which they are needed.
- The controls that act on something are next to it or in its head, never on the other side of the screen.

## 5. Order the inside of each region

From top to bottom: **what is it** (type, name, state), **what do I decide** (the main action), **how is it set** (options), **what is in it** (result before input, summary before detail), **what was said about it** (notes, history).

Put the thing the user came for first. A finished task is opened to check the result, so the result stands above the original description, although it was written later.

At most one main button is visible in a region. If two seem equally important, look at the state of the object: usually each belongs to a different state and only one has to be shown at a time.

## 6. Go through the states

A design that only shows the good case is half a design. Decide for each region what it shows with:

- **nothing** – what to do next, and the button that does it
- **one** item, and **far too many** – what scrolls, what is cut off, how the user finds something
- **long text**, and texts about a third longer in another language
- **the smallest window**, and a very wide one
- **content that is still loading** – the known parts at once, a skeleton for the rest
- **an error** – what happened, what was not lost, the next step
- **a change from outside** while the user is reading or typing
- **the keyboard only**

If a state makes the layout jump, reserve the room for it instead.

## 7. Build it from few parts

- Put every colour, size and duration in one theme file. Components use names, not values. Otherwise the dark theme and every later change become a search through the whole code.
- Build everything clickable on one base component that brings hover, press, selection, focus ring, keyboard and accessible name. Then no control can forget one of them.
- Write a part of an object once and arrange it in several views, so that whatever can be done with the object in one place can be done in the others.
- Show the effect of an action at once and save in the background. Report a failure with a way to repeat it.

Details and defaults are in [interaction.md](references/interaction.md) and [look.md](references/look.md). If the app draws its own frame, menus or dialogs, go through [own-parts.md](references/own-parts.md) as well, above all its last list: everything the system did for these parts is now your job.

## 8. Look at it and take something away

Run the app and take screenshots: light and dark, default and smallest size, empty and full. Code that reads well often looks wrong. Then use it as the user will, once with the mouse and once with the keyboard only, and count the steps of the main action.

Look for:

- left edges that almost line up, uneven gaps, text that is clipped
- what the eye meets first – it should be the main object or the main action, not a border, a badge or a menu
- labels, lines, boxes and icons that can go without anyone missing them. Remove them.

If you could not run it, say so instead of describing it as checked.

## Signs that something is wrong

| Sign | Usual cause and cure |
| --- | --- |
| Every element is in a box | Boxes replace hierarchy. Keep them for things that can be picked up or opened, group the rest by distance |
| A grey description under every label | The label or the place is unclear. Fix that. Explain only what other apps do not have, behind an info button |
| Several filled buttons side by side | Nobody decided what the main action is |
| "Are you sure?" on everyday actions | People learn to click it away. Do it and offer *Undo* |
| A dialog for something that is used all the time | It belongs in a panel or in place |
| A dialog with *Save* for one field | Edit it where it stands |
| A menu that opens a menu that opens a menu | The structure of the code is showing. Use sections in one menu |
| Tiles with numbers at the top of a working tool | Decoration, unless someone acts on these numbers |
| A success message for something the user can see | Say nothing. The change on the screen is the message |
| A setting for every disagreement | Decide. Offer a choice only where users really differ |
| A greyed-out button without a reason | Hide it while it makes no sense, or say what is missing |
| Gradients, glow, emoji as icons, capitals as labels, big rounded cards | Look that says nothing about the content. Take it out |

## Before calling it done

- [ ] The main action takes the fewest possible steps and is visible without searching.
- [ ] Everything has one place, and nothing is said twice.
- [ ] Empty, loading, error, too much and long text have been seen, not only imagined.
- [ ] Nothing jumps when content arrives, a scroll bar appears or a label changes.
- [ ] Light and dark have been looked at. Text has a contrast of at least 4.5:1 on hovered and selected surfaces too.
- [ ] Everything works with the keyboard, and the focus can be seen.
- [ ] No colour carries information alone.
- [ ] The design document of the project, if there is one, describes the new state.
