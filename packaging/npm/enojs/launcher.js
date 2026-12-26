#!/usr/bin/env node
'use strict';
if (!process.env.ENO_EDITION) process.env.ENO_EDITION = 'go';
require('./eno.js');
