// Test fs.writeSync
import fs from 'fs';

const fd = fs.openSync('/tmp/test-writesync.txt', 'w');
console.log('Opened fd:', fd);

const written = fs.writeSync(fd, 'Hello from writeSync!\n');
console.log('Written bytes:', written);

fs.closeSync(fd);
console.log('Closed fd');

const content = fs.readFileSync('/tmp/test-writesync.txt', 'utf8');
console.log('File content:', content);

console.log('✓ fs.writeSync works!');
