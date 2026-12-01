# src/ui — Marklet's component layer

`src/ui` is the only place where Marklet's controls get their look. App code (`App.tsx`, `src/components/`, and `src/pages/`) composes these components and passes data and behavior; it does not restyle them with inline colors, radii, or paddings.

Vendored from huacnlee/noop app/ui (MIT), itself from longbridge/nsh examples/nsh-gallery-ui (Apache-2.0 — see `LICENSE-APACHE`).

## Rules

- New UI uses a `ui` component. If none fits, add or extend one here first, then use it.
- No parallel copies: a control defined outside `src/ui` that duplicates one here is a bug.
- Sizes, radii, spacing, type and the glass surface come from `tokens.ts`; colors from `theme.ts` (`theme.json`).
- Radius ladder, largest first: dialog (16) > field (10) > button / row (8) > icon button (6) > badge (5) > key (4). A small button never gets a pill.
- One set of states everywhere: hover and press are the text color's `fill` steps (`tokens.ts`), keyboard focus is `focusRing`, disabled is half strength with no hover or press.
- API follows gpui-component: an enum `variant` and `size`, positive flags (`loading`, `selected`, `checked`, `tooltip`), never negative switches like `hideX` / `noX`.
- Look follows ReUI / shadcn: flat fills, no decorative borders, no left-border accents. Icons are Lucide (`icons.tsx`).
- Status colors: running blue, waiting yellow, online / done green, error red (`Indicator`, `statusColor`).
