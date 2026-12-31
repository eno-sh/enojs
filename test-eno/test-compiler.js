// Minimal test for Astro compiler issue
import { transform } from '@astrojs/compiler';

const code = `---
const title = "Test"
---
<html>
  <body>{title}</body>
</html>`;

console.log('Starting transform...');

try {
  const result = await transform(code, {
    filename: 'test.astro'
  });
  console.log('Success:', result.code.substring(0, 100));
} catch (err) {
  console.error('Error:', err.message);
  console.error('Stack:', err.stack);
}
