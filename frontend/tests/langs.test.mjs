import test from 'node:test';
import assert from 'node:assert/strict';
import { dictLanguagePicker, langNote, langName } from '../langs.js';

test('the picker offers the installed languages, selects the chosen one and says when only English is installed', () => {
  const many = dictLanguagePicker(['eng', 'fre', 'ger'], ['fre']);
  assert.match(many, /<option value="fre" selected>Français/);
  assert.ok(many.includes('Allemand') && many.includes('complète'));
  const one = dictLanguagePicker(['eng'], ['eng']);
  assert.ok(one.includes('réinstallez'));
  assert.ok(!/<option value="fre"/.test(one) || /<option value="fre"[^>]*disabled/.test(one));
});

test('an unknown language code is shown as is', () => {
  assert.equal(langName('xyz'), 'xyz');
});

test('the note says which senses fell back to another language, and is silent otherwise', () => {
  assert.equal(langNote(['fre'], 'fre'), '');
  assert.equal(langNote([], 'fre'), '');
  assert.ok(langNote(['fre', 'eng'], 'fre').includes('Anglais'));
  assert.ok(langNote(['eng'], 'fre').startsWith('Ce mot'));
});
