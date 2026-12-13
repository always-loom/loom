---
name: "webapp-testing"
description: "Toolkit for interacting with and testing local web applications using Playwright. Supports verifying frontend functionality, debugging UI behavior, capturing browser screenshots, and viewing browser logs."
---

# Web Application Testing

To test local web applications, write native Playwright scripts in the language the project uses. The Python helper scripts are available, but a Next.js/Node project should use its installed Playwright package (`@playwright/test` or `playwright`) and run from the project root.

**Helper Scripts Available**:
- `scripts/with_server.py` - Manages server lifecycle (supports multiple servers)

**Always run scripts with `--help` first** to see usage. DO NOT read the source until you try running the script first and find that a customized solution is abslutely necessary. These scripts can be very large and thus pollute your context window. They exist to be called directly as black-box scripts rather than ingested into your context window.

## Decision Tree: Choosing Your Approach

```
User task → Is it static HTML?
    ├─ Yes → Read HTML file directly to identify selectors
    │         ├─ Success → Write Playwright script using selectors
    │         └─ Fails/Incomplete → Treat as dynamic (below)
    │
    └─ No (dynamic webapp) → Is the server already running?
        ├─ No → Run: python scripts/with_server.py --help
        │        Then use the helper + write simplified Playwright script
        │
        └─ Yes → Reconnaissance-then-action:
            1. Navigate and wait for networkidle
            2. Take screenshot or inspect DOM
            3. Identify selectors from rendered state
            4. Execute actions with discovered selectors
```

The examples below use Python because the bundled helper is Python. For a Node/Next project, keep the same server management and Playwright calls in the project's Node package; selectors, waits, and assertions are unchanged.

## Example: Using with_server.py

To start a server, run `--help` first, then use the helper:

**Single server:**
```bash
python scripts/with_server.py --server "npm run dev" --port 5173 -- python your_automation.py
```

**Multiple servers (e.g., backend + frontend):**
```bash
python scripts/with_server.py \
  --server "cd backend && python server.py" --port 3000 \
  --server "cd frontend && npm run dev" --port 5173 \
  -- python your_automation.py
```

To create an automation script, include only Playwright logic (servers are managed automatically):
```python
from playwright.sync_api import sync_playwright

with sync_playwright() as p:
    browser = p.chromium.launch(headless=True) # Always launch chromium in headless mode
    page = browser.new_page()
    page.goto('http://localhost:5173') # Server already running and ready
    page.wait_for_load_state('networkidle') # CRITICAL: Wait for JS to execute
    # ... your automation logic
    browser.close()
```

## Reconnaissance-Then-Action Pattern

1. **Inspect rendered DOM**:
   ```python
   page.screenshot(path='/tmp/inspect.png', full_page=True)
   content = page.content()
   page.locator('button').all()
   ```

2. **Identify selectors** from inspection results

3. **Execute actions** using discovered selectors

## Common Pitfall

❌ **Don't** inspect the DOM before waiting for `networkidle` on dynamic apps
✅ **Do** wait for `page.wait_for_load_state('networkidle')` before inspection

## Playwright Pitfalls for Local Apps

- **Scope duplicate selectors.** The same accessible name can exist in more than one region (for example, a social link in a footer's social row and a same-named link in a community menu). A bare `getByRole('link', { name: 'GitHub' })` then fails strict mode or picks the wrong one. Scope to the container that owns the element (`footer nav[aria-label="Social links"]`) or filter by its content; use `.first()` only when the first match is the one you mean, and assert which one it was.
- **Use a real image fixture for uploads.** Generate the file with the project's image library at a normal size (for example 64×64 with `sharp`) and check its metadata before uploading. Hand-written 1×1 or unusual color-type PNGs can be rejected by the app's re-encode path and leave the hidden URL empty while the form still looks saved. If the upload reports success but the serialized URL/DB value is empty, suspect the fixture before the action. Target the `input[type=file]` directly when the visible control is a label wrapping a hidden input.
- **Separate dev-only console noise from app errors.** Next dev can emit CSP `style-src 'unsafe-inline'` warnings for React inline styles. Filter only that known message; still fail on hydration mismatches, attribute mismatches, and uncaught exceptions. A clean HTTP response is not a clean console.
- **Match form controls precisely.** `getByLabel('Password')` can match a password input plus a nearby show/hide button. Scope to `input[type=password]` or use an exact accessible-name filter; don't assume one label means one control.
- **Run the repo's Playwright from the repo.** For a Node/Next project use the installed Playwright package and run the script from the project root so module resolution works; a standalone script outside the project may need the project's `node_modules` on `NODE_PATH`. The Python helper is a starting point, not a requirement.

## Best Practices

- **Use bundled scripts as black boxes** - To accomplish a task, consider whether one of the scripts available in `scripts/` can help. These scripts handle common, complex workflows reliably without cluttering the context window. Use `--help` to see usage, then invoke directly. 
- Use the synchronous API for simple scripts in your language (`sync_playwright()` in Python; Playwright's sync API in Node)
- Always close the browser when done
- Use descriptive selectors: `text=`, `role=`, CSS selectors, or IDs
- Add appropriate waits: `page.wait_for_selector()` or `page.wait_for_timeout()`

## Livewire/Filament forms

- **Livewire/Filament forms can contain multiple submit buttons.** A hidden user menu or dropdown may expose a `Sign out` submit button before the real `Sign in` control. Click the visible control by its accessible text (`getByRole('button', { name: 'Sign in' })`) instead of the first `button[type=submit]`; a wrong match can submit the wrong action or do nothing.
- **Wait for app readiness, not just `networkidle`.** Livewire and Filament hydrate after the initial navigation, so a `networkidle` wait can return before the form is interactive. Wait for the specific field or button to be visible and attached before filling or clicking it.

## Admin-Driven Content Checks

When an admin form writes settings/JSON that public pages read, verify the round trip, not just the form:
1. Save in the admin form and confirm the server response; if the form has a serialized hidden value or a DB view, check that too.
2. Reload the public page and assert the rendered content. The public DOM is the source of truth for users; an admin form that looks correct is not proof.
3. Cover the negative cases: an empty/invalid row must be hidden, not render an empty link; an uploaded asset must fetch and render; a legacy record missing the new keys must fall back to defaults without dropping sibling sections.
4. Use `next dev` for fast UI iteration, but finish with a `next start` smoke; a green dev run is not production evidence.

## Reference Files

- **examples/** - Examples showing common patterns:
  - `element_discovery.py` - Discovering buttons, links, and inputs on a page
  - `static_html_automation.py` - Using file:// URLs for local HTML
  - `console_logging.py` - Capturing console logs during automation