#!/usr/bin/env node
// web/scripts/check-licenses.mjs
//
// npm bağımlılıklarının lisanslarını package-lock.json üzerinden denetler.
// Rust tarafındaki `cargo deny` lisans kontrolünün web karşılığıdır.
// Dış bağımlılık yoktur; yalnızca Node >= 20 yerleşik modülleri kullanılır.
//
// Kullanım:
//   node scripts/check-licenses.mjs
//   node scripts/check-licenses.mjs --json

import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const WEB_DIR = path.resolve(SCRIPT_DIR, '..');
const LOCK_PATH = path.join(WEB_DIR, 'package-lock.json');
const JSON_MODE = process.argv.includes('--json');

// CLAUDE.md §4.1 ve deny.toml ile aynı liste. 0BSD bilinçli olarak listede yok.
const ALLOWED_LICENSES = new Set([
  'MIT',
  'Apache-2.0',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'ISC',
  'Zlib',
  'MPL-2.0',
  'CC0-1.0',
  'CC-BY-4.0',
  'Unicode-3.0',
  'Unicode-DFS-2016',
]);

// Yalnızca lock girdisinde `dev: true` olan paketlere uygulanır.
// Üretim (dev olmayan) paketinde bu lisanslar çıkarsa HATA sayılır.
const DEV_ONLY_EXCEPTIONS = new Map([
  ['MIT-0', "MIT'den serbest, atıf gerektirmez; yalnız test (jsdom bağımlılığı); ekip onayı bekliyor"],
  ['BlueOak-1.0.0', 'serbest lisans; yalnız geliştirme aracı; ekip onayı bekliyor'],
]);

// WITH ifadeleri ancak tam eşleşmeyle açıkça onaylandıktan sonra kabul edilir.
const ALLOWED_WITH_EXPRESSIONS = new Set();

const UNKNOWN_LICENSE = 'BİLİNMİYOR';
const NODE_MODULES_MARKER = 'node_modules/';

// SPDX belirteçleri: parantezler ve lisans kimlikleri (ör. MIT, BSD-3-Clause, 0BSD).
const TOKEN_PATTERN = /\s+|\(|\)|[A-Za-z0-9][A-Za-z0-9.+:-]*/y;

function tokenizeSpdx(expression) {
  const tokens = [];
  TOKEN_PATTERN.lastIndex = 0;
  while (TOKEN_PATTERN.lastIndex < expression.length) {
    const index = TOKEN_PATTERN.lastIndex;
    const match = TOKEN_PATTERN.exec(expression);
    if (!match) throw new Error(`tanınmayan karakter: ${expression[index]}`);
    if (match[0].trim() !== '') tokens.push(match[0]);
  }
  return tokens;
}

function compareStrings(a, b) {
  if (a === b) return 0;
  return a < b ? -1 : 1;
}

function compareRecords(a, b) {
  return compareStrings(a.name, b.name) || compareStrings(a.version, b.version);
}

// AND: tüm dallar izinli olmalı. OR: en az bir dal izinli olmalı.
function combineAnd(left, right) {
  return {
    ok: left.ok && right.ok,
    usesException: left.usesException || right.usesException,
    warnings: [...left.warnings, ...right.warnings],
    text: `${left.text} AND ${right.text}`,
  };
}

function combineOr(left, right) {
  const ok = left.ok || right.ok;
  if (!ok) {
    return {
      ok: false,
      usesException: false,
      warnings: [...left.warnings, ...right.warnings],
      text: `${left.text} OR ${right.text}`,
    };
  }
  // Önce hem istisnasız hem uyarısız geçen dalı tercih et.
  const accepted = [left, right].filter((node) => node.ok);
  const chosen = accepted.find((node) => !node.usesException && node.warnings.length === 0)
    ?? accepted.find((node) => !node.usesException)
    ?? accepted.find((node) => node.warnings.length === 0)
    ?? accepted[0];
  return {
    ok: true,
    usesException: chosen.usesException,
    warnings: chosen.warnings,
    text: `${left.text} OR ${right.text}`,
  };
}

class SpdxParser {
  constructor(tokens, devOnly) {
    this.tokens = tokens;
    this.devOnly = devOnly;
    this.index = 0;
  }

  peek() {
    return this.tokens[this.index];
  }

  next() {
    const token = this.tokens[this.index];
    this.index += 1;
    return token;
  }

  parse() {
    const node = this.parseOr();
    if (this.index < this.tokens.length) {
      throw new Error(`beklenmeyen belirteç: ${this.peek()}`);
    }
    return node;
  }

  parseOr() {
    let node = this.parseAnd();
    while (this.peek() === 'OR') {
      this.next();
      node = combineOr(node, this.parseAnd());
    }
    return node;
  }

  parseAnd() {
    let node = this.parseWith();
    while (this.peek() === 'AND') {
      this.next();
      node = combineAnd(node, this.parseWith());
    }
    return node;
  }

  parseWith() {
    const isIdentifier = this.peek() !== '(';
    const node = this.parsePrimary();
    if (this.peek() !== 'WITH') return node;
    if (!isIdentifier) throw new Error('WITH sol tarafında yalnızca tek lisans kimliği olabilir');
    this.next();
    const exception = this.next();
    if (!exception || ['AND', 'OR', 'WITH', '(', ')'].includes(exception)) {
      throw new Error('WITH istisnası eksik veya geçersiz');
    }
    const text = `${node.text} WITH ${exception}`;
    const allowed = ALLOWED_WITH_EXPRESSIONS.has(text);
    return {
      ...node,
      ok: node.ok && allowed,
      usesException: true,
      text,
      warnings: allowed ? node.warnings : [...node.warnings, `WITH ifadesi izin listesinde değil: ${text}.`],
    };
  }

  parsePrimary() {
    const token = this.next();
    if (token === '(') {
      const inner = this.parseOr();
      if (this.next() !== ')') throw new Error('kapanmayan parantez');
      return { ...inner, text: `(${inner.text})` };
    }
    if (token === undefined) throw new Error('lisans ifadesi eksik');
    if (token === 'AND' || token === 'OR' || token === 'WITH' || token === ')') {
      throw new Error(`beklenmeyen belirteç: ${token}`);
    }
    return this.evaluateIdentifier(token);
  }

  evaluateIdentifier(identifier) {
    if (ALLOWED_LICENSES.has(identifier)) {
      return { ok: true, usesException: false, warnings: [], text: identifier };
    }
    const exceptionReason = this.devOnly ? DEV_ONLY_EXCEPTIONS.get(identifier) : undefined;
    if (exceptionReason) {
      return {
        ok: true,
        usesException: true,
        warnings: [`${identifier} istisnası uygulandı: ${exceptionReason}.`],
        text: identifier,
      };
    }
    return { ok: false, usesException: false, warnings: [], text: identifier };
  }
}

export function evaluateLicenseExpression(expression, devOnly) {
  const trimmed = expression.trim();
  if (trimmed === '' || trimmed === UNKNOWN_LICENSE) {
    return { ok: false, warnings: ['lock girdisinde ve package.json içinde lisans bilgisi yok.'] };
  }
  try {
    const node = new SpdxParser(tokenizeSpdx(trimmed), devOnly).parse();
    return { ok: node.ok, warnings: node.warnings };
  } catch (error) {
    return {
      ok: false,
      warnings: [`lisans ifadesi çözümlenemedi (${trimmed}): ${error.message}.`],
    };
  }
}

// package.json'daki eski/yeni lisans biçimlerini tek bir ifadeye çevirir.
export function licenseFromManifest(manifest) {
  if (typeof manifest.license === 'string' && manifest.license.trim() !== '') {
    return manifest.license.trim();
  }
  if (
    manifest.license &&
    typeof manifest.license === 'object' &&
    typeof manifest.license.type === 'string' &&
    manifest.license.type.trim() !== ''
  ) {
    return manifest.license.type.trim();
  }
  if (Array.isArray(manifest.licenses)) {
    const identifiers = manifest.licenses
      .map((item) => (typeof item === 'string' ? item : item?.type))
      .filter((item) => typeof item === 'string' && item.trim() !== '')
      .map((item) => item.trim());
    if (identifiers.length > 0) return identifiers.join(' OR ');
  }
  return null;
}

// node_modules/<yol>/package.json varsa lisansını okur; yoksa null döner.
function readManifestLicense(packagePath) {
  const manifestPath = path.join(WEB_DIR, ...packagePath.split('/'), 'package.json');
  if (!existsSync(manifestPath)) return null;
  try {
    return licenseFromManifest(JSON.parse(readFileSync(manifestPath, 'utf8')));
  } catch {
    return null;
  }
}

function resolveLicense(packagePath, entry) {
  if (typeof entry.license === 'string' && entry.license.trim() !== '') {
    return entry.license.trim();
  }
  return readManifestLicense(packagePath) ?? UNKNOWN_LICENSE;
}

function packageNameFromPath(packagePath) {
  const index = packagePath.lastIndexOf(NODE_MODULES_MARKER);
  return index === -1 ? packagePath : packagePath.slice(index + NODE_MODULES_MARKER.length);
}

function collectPackages(packages) {
  const records = [];
  for (const [packagePath, entry] of Object.entries(packages)) {
    // Kök paket (nasoframe-web) denetlenmez.
    if (packagePath === '') continue;
    if (!entry || typeof entry !== 'object') continue;

    const license = resolveLicense(packagePath, entry);
    // npm'de devOptional = üretimdeki isteğe bağlı bir bağımlılık da bu pakete ihtiyaç duyar.
    const devOnly = entry.dev === true;
    const evaluation = evaluateLicenseExpression(license, devOnly);

    records.push({
      path: packagePath,
      name: packageNameFromPath(packagePath),
      version: typeof entry.version === 'string' && entry.version !== '' ? entry.version : '(sürüm yok)',
      devOnly,
      license,
      ok: evaluation.ok,
      warnings: evaluation.warnings,
    });
  }
  records.sort(compareRecords);
  return records;
}

// İzinli paketleri ham lisans ifadesine göre sayar (çoklu satır: sayıya göre azalan).
function licenseSummary(records) {
  const counts = new Map();
  for (const record of records) {
    if (!record.ok) continue;
    counts.set(record.license, (counts.get(record.license) ?? 0) + 1);
  }
  return [...counts.entries()]
    .sort((a, b) => b[1] - a[1] || compareStrings(a[0], b[0]))
    .map(([license, count]) => ({ license, count }));
}

function printTextReport(records) {
  const rejected = records.filter((record) => !record.ok);
  const warnings = records.filter((record) => record.ok && record.warnings.length > 0);
  const production = records.filter((record) => !record.devOnly).length;
  const development = records.length - production;
  const summary = licenseSummary(records);

  console.log('NasoFrame web lisans denetimi');
  console.log(`Kaynak: ${LOCK_PATH}`);
  console.log(`Paket: ${records.length} (üretim: ${production}, geliştirme: ${development})`);
  console.log('');
  console.log('Lisans dağılımı (izinli):');

  if (summary.length === 0) {
    console.log('  (izinli paket yok)');
  } else {
    const width = Math.max(16, ...summary.map((item) => item.license.length));
    for (const item of summary) {
      console.log(`  ${item.license.padEnd(width)}  ${String(item.count).padStart(4)}`);
    }
  }

  if (warnings.length > 0) {
    console.log('');
    console.log(`UYARI: ${warnings.length} paket uyarıyla geçti (istisnalar ekip onayı bekliyor):`);
    for (const record of warnings) {
      console.log(`  ${record.name}@${record.version} (${record.license})`);
      for (const warning of record.warnings) {
        console.log(`    - ${warning}`);
      }
    }
  }

  if (rejected.length > 0) {
    console.log('');
    console.log('Reddedilen paketler:');
    for (const record of rejected) {
      console.log(`RET: ${record.name}@${record.version} (${record.license})`);
      for (const warning of record.warnings) {
        console.log(`    - ${warning}`);
      }
    }
    console.log('');
    console.log(`Sonuç: ${rejected.length} paket reddedildi.`);
    process.exitCode = 1;
    return;
  }

  console.log('');
  console.log('Sonuç: tüm paketler izin listesinde ya da geliştirme istisnasında (istisnalar ekip onayı bekliyor).');
}

function printJsonReport(lock, records) {
  const rejected = records.filter((record) => !record.ok);
  const warnings = records.filter((record) => record.ok && record.warnings.length > 0);
  const production = records.filter((record) => !record.devOnly).length;

  const report = {
    lockfile: LOCK_PATH,
    lockfileVersion: lock.lockfileVersion ?? null,
    totals: {
      packages: records.length,
      production,
      development: records.length - production,
      warnings: warnings.length,
      rejected: rejected.length,
    },
    allowedLicenses: [...ALLOWED_LICENSES],
    devOnlyExceptions: [...DEV_ONLY_EXCEPTIONS.keys()],
    licenses: licenseSummary(records),
    warnings: warnings.map((record) => ({
      package: record.name,
      version: record.version,
      license: record.license,
      path: record.path,
      devOnly: record.devOnly,
      reasons: record.warnings,
    })),
    rejected: rejected.map((record) => ({
      package: record.name,
      version: record.version,
      license: record.license,
      path: record.path,
      devOnly: record.devOnly,
      reasons: record.warnings,
    })),
    ok: rejected.length === 0,
  };

  process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
  if (rejected.length > 0) process.exitCode = 1;
}

function main() {
  if (!existsSync(LOCK_PATH)) {
    console.error(`HATA: package-lock.json bulunamadı: ${LOCK_PATH}`);
    process.exitCode = 1;
    return;
  }

  let lock;
  try {
    lock = JSON.parse(readFileSync(LOCK_PATH, 'utf8'));
  } catch (error) {
    console.error(`HATA: package-lock.json okunamadı: ${error.message}`);
    process.exitCode = 1;
    return;
  }

  if (lock.lockfileVersion !== 3 || !lock.packages || typeof lock.packages !== 'object') {
    console.error(
      `HATA: lockfileVersion 3 ve "packages" nesnesi bekleniyordu (bulunan sürüm: ${lock.lockfileVersion}).`,
    );
    process.exitCode = 1;
    return;
  }

  const records = collectPackages(lock.packages);

  if (JSON_MODE) {
    printJsonReport(lock, records);
  } else {
    printTextReport(records);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main();
}
