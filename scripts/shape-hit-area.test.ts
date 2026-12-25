import { readFileSync } from 'node:fs';
import { expect, it } from 'vitest';

// Regression (P2-10 8c code review P2-1): a shape's target must not take a press inside the shape, or a page-sized
// shape stops a comment being placed on its page. Only the stroked outline takes pointer events.
it('keeps a shape target box out of hit testing and takes presses on its outline only', () => {
  const css = readFileSync('src/PenTool.module.css', 'utf8');
  expect(css).toContain('.shapeTarget{pointer-events:none}');
  expect(css).toContain('.hitArea{position:absolute;inset:0;width:100%;height:100%;overflow:visible;pointer-events:none}');
  expect(css).toContain('.hit{fill:none;stroke:transparent;stroke-width:10px;pointer-events:stroke;');
  expect(css.indexOf('.target{')).toBeLessThan(css.indexOf('.shapeTarget{pointer-events:none}'));
  expect(readFileSync('src/ShapeLayer.tsx', 'utf8')).toContain('className={`${s.target} ${s.shapeTarget} ');
});
