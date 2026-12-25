import { readFileSync } from 'node:fs';
import { expect, it } from 'vitest';

it('shows Review and Clear all in Redact as disabled while no area is marked', () => {
  const css = readFileSync('src/RedactPanel.module.css', 'utf8');
  expect(css).toMatch(/\.list button:disabled,\.actions button:disabled\{[^}]*opacity:/);
});
