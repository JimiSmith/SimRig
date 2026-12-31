---
title: VRS DirectForce Pro and R295 on Linux
nav: VRS
order: 7
status: partial
tested: a DirectForce Pro base (force feedback test), its pedals (brake and throttle) and an R295 steering wheel (buttons and clutch)
summary: DirectForce Pro wheel base with its settings, its pedals, and the R295 steering wheel
description: >-
  Use a VRS DirectForce Pro wheel base, its pedals and the R295 steering wheel on Linux: force
  feedback, and the base's rotation, filter and feel set with SimRig.
lede: >-
  The DirectForce Pro on Linux with force feedback, and the base's own settings in the same app as
  the rest of the rig.
card: { label: "Wheel base", art: [base.svg], driver: "hid-universal-pidff, in Linux from 6.15", tested: "DirectForce Pro, its pedals, R295" }
---

## Models

| Models | What SimRig does |
|---|---|
| DirectForce Pro | Live steering, force feedback, rotation and the base's settings |
| DirectForce Pro pedals | Live inputs, on their own USB |
| R295 steering wheel | Live buttons and clutch, on its own USB |
{: .table-scroll}

## Driver

Force feedback comes from
[hid-universal-pidff](https://github.com/JacKeTUs/universal-pidff), part of Linux since 6.15.
On older kernels SimRig builds it with DKMS. The pedals and the R295 work with the kernel's own
driver. SimRig adds the access rules that games need to find the base and the pedals.

## What you can set

- **Rotation**, from 180° to 2160°, and **force feedback strength**.
- **The feel of the wheel**: damper, friction, inertia and centering spring, each from the base, the
  game or both.
- **The force feedback filter**: its mode (Legacy, Basic or Advanced) and the settings of each mode.
- **End stops**, static force reduction and non-linearity.
- **Test force feedback**, to check the base before opening a game.

The first time, run **Set up the SimRig profile** on the screen of the base: it adds a profile for
SimRig, as a copy of one that is there. SimRig switches the base to it each time it starts, and its
presets switch between setups.

A change is felt at once. It lasts until the base is switched off, unless it is saved: then the base
keeps it, for other computers too.

## Limits

- SimRig changes only a profile of its own, `__SimRig__Generated`: the profiles made in VRS One stay
  as they are. The other profiles are managed in VRS One.
- The torque limit is shown, not changed. The center, the calibration, the firmware and the factory
  reset stay in VRS One.
- While VRS One changes the base, SimRig refuses changes and says why.
- The pedals are set up by pressing each one, and again when they are plugged into their controller
  differently.
- The R295's own settings (LEDs, clutch mode, rotary modes) are not supported yet.
