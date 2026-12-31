import fs from 'fs';
console.log('writeSync:', typeof fs.writeSync);
console.log('fs keys:', Object.keys(fs).filter(k => k.includes('write')).join(', '));
