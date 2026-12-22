node --input-type=module <<'JS'
let marked;
try {
  ({ marked } = await import('./src/marked.ts'));
} catch (error) {
  console.error(error.message);
  process.exit(125);
}
const markdown = `* [ ] Prepare

  * [ ] Install
  * [x] Update
  * [ ] Inspect
* [x] Verify

  * [x] Lists
  * [ ] Tables

    * [ ] Nested case`;
const html = marked.parse(markdown);
console.log(html);
process.exit(/<li><input[^>]*>\s*<p>/.test(html) ? 1 : 0);
JS
