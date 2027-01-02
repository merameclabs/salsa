// The page of a file address (`../page.rs`). It makes better what works without it: the list of
// files keeps up with what is offered, and files go back in parts, from wherever they are wanted,
// so that no request is long and one that breaks off loses nothing. Written for old browsers.
(function () {
  'use strict';
  var base = document.documentElement.getAttribute('data-base');
  var list = document.getElementById('files');
  var form = document.getElementById('send');

  function ask(method, path, body, done) {
    var x = new XMLHttpRequest();
    x.open(method, base + path);
    x.onload = function () {
      var answer = null;
      try {
        answer = JSON.parse(x.responseText);
      } catch (e) {
        answer = null;
      }
      done(x.status, answer, x);
    };
    x.onerror = x.onabort = function () {
      done(0, null, x);
    };
    x.send(body);
    return x;
  }

  function size(n) {
    var units = ['bytes', 'KB', 'MB', 'GB', 'TB'];
    var i = 0;
    while (n >= 1000 && i < units.length - 1) {
      n /= 1000;
      i++;
    }
    return (i === 0 || n >= 100 ? Math.round(n) : n.toFixed(1)) + ' ' + units[i];
  }

  function add(parent, name, text) {
    var e = document.createElement(name);
    if (text) e.appendChild(document.createTextNode(text));
    parent.appendChild(e);
    return e;
  }

  function link(parent, path, text) {
    var a = add(parent, 'a', text);
    a.href = base + path;
    return a;
  }

  function show(files) {
    while (list.firstChild) list.removeChild(list.firstChild);
    if (!files.length) {
      add(list, 'p', 'Nothing yet. Files show up here as soon as they are offered.');
      return;
    }
    var ul = add(list, 'ul');
    for (var i = 0; i < files.length; i++) {
      var li = add(ul, 'li');
      link(li, '/get/' + files[i].id, files[i].name);
      add(li, 'span', ' ' + size(files[i].size));
    }
    if (files.length > 1) link(add(list, 'p'), '/get/all', 'Download all as one ZIP file');
  }

  function over() {
    document.body.className = 'over';
    var p = document.getElementById('over');
    p.style.display = 'block';
    if (p.focus) p.focus();
  }

  function watch(seen) {
    ask('GET', '/list?seen=' + seen, null, function (status, answer) {
      if (status === 200 && answer) {
        if (answer.seen !== seen) show(answer.files);
        watch(answer.seen);
      } else if (status === 404 || status === 403) {
        over();
      } else {
        setTimeout(function () {
          watch(seen);
        }, 5000);
      }
    });
  }
  if (list) watch(Number(list.getAttribute('data-seen')));

  if (!form || !window.File || !File.prototype.slice || !window.JSON) return;
  var picker = document.getElementById('picker');
  var rows = document.getElementById('sent');
  var button = document.getElementById('go');
  button.style.display = 'none';
  picker.onchange = function () {
    send(picker.files);
    form.reset();
  };
  if ('webkitdirectory' in picker) {
    var label = add(form, 'label', 'Or a whole folder: ');
    var folder = add(label, 'input');
    folder.type = 'file';
    folder.webkitdirectory = true;
    folder.onchange = function () {
      send(folder.files);
      form.reset();
    };
  }

  function send(chosen) {
    var files = [];
    var names = [];
    var total = 0;
    for (var i = 0; i < chosen.length; i++) {
      files.push(chosen[i]);
      total += chosen[i].size;
      names.push({
        name: chosen[i].webkitRelativePath || chosen[i].name,
        size: chosen[i].size,
        modified: Math.floor((chosen[i].lastModified || 0) / 1000) || null,
      });
    }
    if (!files.length) return;
    var row = add(rows, 'li');
    add(row, 'b', files.length === 1 ? names[0].name : files.length + ' files');
    var says = add(row, 'span');
    says.setAttribute('role', 'status');
    function say(text) {
      says.textContent = ' ' + text;
    }
    say('asking');
    var before = [];
    var sum = 0;
    for (i = 0; i < files.length; i++) {
      before.push(sum);
      sum += files[i].size;
    }
    function begin(status, answer) {
      if (status === 503) {
        say('waiting for the others');
        setTimeout(start, 5000);
        return;
      }
      if (status !== 200 || !answer) {
        say(answer && answer.why ? 'not sent: ' + answer.why : 'not sent: try again');
        return;
      }
      var failures = 0;
      var part = answer.part;
      var path = '/send/' + answer.id;
      function next(status, now) {
        if (status === 404 || status === 403) {
          say('not sent: this address has ended');
          return;
        }
        if (status === 503) {
          // As many go at once as may: this one's turn comes.
          say('waiting for the others');
          setTimeout(function () {
            ask('GET', path, null, next);
          }, 5000);
          return;
        }
        if (status !== 200 || !now) {
          failures++;
          say('the connection broke; trying again');
          // Smaller parts get through more.
          if (failures > 1) part = Math.max(262144, Math.floor(part / 2));
          setTimeout(function () {
            ask('GET', path, null, next);
          }, Math.min(30000, 1000 * failures));
          return;
        }
        failures = 0;
        if (now.state === 'done') {
          say('sent, ' + size(total));
        } else if (now.state === 'ended') {
          say('not sent: ' + now.why);
        } else if (now.state === 'send') {
          var file = files[now.file];
          var x = ask(
            'POST',
            path + '?file=' + now.file + '&offset=' + now.offset,
            file.slice(now.offset, Math.min(file.size, now.offset + part)),
            next,
          );
          if (x.upload) {
            x.upload.onprogress = function (e) {
              var gone = before[now.file] + now.offset + e.loaded;
              say(Math.floor((100 * Math.min(gone, total)) / total) + '% of ' + size(total));
            };
          }
        } else {
          say('waiting for the person to take it');
          ask('GET', path, null, next);
        }
      }
      next(200, { state: 'waiting' });
    }
    function start() {
      ask('POST', '/send', JSON.stringify({ files: names }), begin);
    }
    start();
  }
})();
