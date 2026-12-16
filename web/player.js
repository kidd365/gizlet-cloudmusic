const select = selector => document.querySelector(selector);
const hosted = window.parent !== window;
const english = !navigator.language.startsWith("zh");
const localize = (zh, en) => english ? en : zh;
const tracks = [
  { name: localize("星河来信", "Starlight"), bpm: 90, notes: [62,69,73,76,74,69,66,64,59,66,71,73,69,64,61,57] },
  { name: localize("海岸慢车", "Coastal Train"), bpm: 108, notes: [60,64,67,71,69,64,67,62,57,60,64,67,65,62,59,55] },
  { name: localize("夜航", "Night Crossing"), bpm: 80, notes: [54,61,66,68,69,73,68,64,50,57,62,66,64,61,59,56] }
];
const audio = new Audio();
const queue = select("ol");
const statusLabel = select("#status");
const timeline = select("input[type=range]");
const spectrum = select("canvas");
const drawing = spectrum.getContext("2d");
const buttons = [...document.querySelectorAll("button")];
const seconds = value => String(Math.floor(value / 60)).padStart(2,"0") + ":" + String(Math.floor(value % 60)).padStart(2,"0");
let current = 0;
let cursor = 0;
let controls;
let analyzer;
let context;
let levels;
let lastFrame = 0;
let trouble = false;

function compose(track) {
  const rate = 22050;
  const beat = 30 / track.bpm;
  const count = Math.round(beat * 96 * rate);
  const buffer = new ArrayBuffer(44 + count * 2);
  const header = new DataView(buffer);
  function write(offset, word) {
    for (let position = 0; position < word.length; position++) header.setUint8(offset + position, word.charCodeAt(position));
  }
  write(0,"RIFF");
  header.setUint32(4,buffer.byteLength - 8,true);
  write(8,"WAVEfmt ");
  header.setUint32(16,16,true);
  header.setUint16(20,1,true);
  header.setUint16(22,1,true);
  header.setUint32(24,rate,true);
  header.setUint32(28,rate*2,true);
  header.setUint16(32,2,true);
  header.setUint16(34,16,true);
  write(36,"data");
  header.setUint32(40,count*2,true);
  const signal = new Float32Array(count);
  function note(start, pitch, volume, decay) {
    const omega = 2 * Math.PI * 440 * 2 ** ((pitch-69)/12);
    const first = Math.round(start*rate);
    const end = Math.min(count, first + rate * 2);
    for (let sample = first; sample < end; sample++) {
      const time = (sample-first)/rate;
      const wave = Math.sin(omega*time) + 0.22*Math.sin(2.002*omega*time);
      signal[sample] += wave * volume * Math.min(time*110,1) * Math.exp(-decay*time);
    }
  }
  for (let tick=0; tick<96; tick++) {
    const pitch = track.notes[tick%16] + [0,0,5,5,-2,0][Math.floor(tick/16)];
    if (tick%4===0) {
      note(tick*beat,pitch-24,.28,2.5);
      note(tick*beat,pitch-5,.10,2);
    }
    note(tick*beat,pitch,.23,5);
    note((tick+1.5)*beat,pitch+12,.063,6);
  }
  const samples = new Int16Array(buffer,44);
  for (let sample=0; sample<count; sample++) {
    samples[sample] = 31000*Math.tanh(signal[sample])*Math.min(1,(count-sample)/rate);
  }
  return URL.createObjectURL(new Blob([buffer],{type:"audio/wav"}));
}

function render() {
  const song = tracks[current];
  const display = value => String(value+1).padStart(2,"0");
  if (!hosted) select("#import").firstChild.nodeValue = localize("打开音乐","Open files");
  select("#index").textContent = display(current) + " / " + display(tracks.length-1);
  select("h1").textContent = song.name;
  select("#artist").textContent = song.notes ? localize("云音原创 · 网页试听","CloudWave · Original") : localize("本地文件","Local file");
  document.body.classList.toggle("playing", !audio.paused);
  statusLabel.textContent = trouble ? localize("无法播放，按 R 换曲","Can't play · R to skip") :
    audio.paused ? localize("按 A 播放","A to play") : localize("正在播放","Playing");
  select("#hint").textContent = localize("左右快进退 10 秒 · 在线曲库请用掌机","Seek ±10s · Streaming on handheld");
  const labels = [
    localize("上首","Prev"),
    audio.paused ? localize("播放","Play") : localize("暂停","Pause"),
    localize("下首","Next"),
    queue.hidden ? localize("队列","Queue") : localize("返回","Back"),
    audio.loop ? localize("单曲","One") : localize("循环","All")
  ];
  if (!queue.hidden) labels[1] = localize("选择","Pick");
  buttons.forEach((button,index) => button.querySelector("span").textContent=labels[index]);
  const start = Math.max(0,Math.min(cursor-1,tracks.length-4));
  queue.replaceChildren(...tracks.slice(start,start+4).map((item,index) => {
    const row = document.createElement("li");
    const position = index+start;
    row.textContent = display(position) + "   " + item.name;
    row.setAttribute("aria-current",String(position===cursor));
    row.onclick = () => choose(position,true);
    return row;
  }));
}

function updateTime() {
  const duration = audio.duration || 0;
  select("#elapsed").textContent = seconds(audio.currentTime);
  select("#duration").textContent = seconds(duration);
  timeline.value = duration ? Math.round(1000*audio.currentTime/duration) : 0;
}

async function play() {
  try {
    if (!context) {
      context = new AudioContext();
      analyzer = context.createAnalyser();
      analyzer.fftSize = 1024;
      levels = new Uint8Array(analyzer.frequencyBinCount);
      context.createMediaElementSource(audio).connect(analyzer).connect(context.destination);
    }
    await Promise.all([context.resume(),audio.play()]);
    trouble = false;
  } catch (error) {
    if (error.name !== "AbortError") trouble = true;
  }
  render();
}

function choose(index,autoplay) {
  audio.pause();
  trouble = false;
  current = (index + tracks.length) % tracks.length;
  cursor = current;
  const song = tracks[current];
  if (!song.url) song.url = compose(song);
  audio.src = song.url;
  queue.hidden = true;
  select("#info").hidden = false;
  render();
  if (autoplay) play();
}

function action(key) {
  if (key==="a" || key==="start") {
    if (!queue.hidden) return choose(cursor,true);
    if (audio.paused) return play();
    audio.pause();
  } else if (key==="l1" || key==="r1") {
    return choose(current+(key==="l1"?-1:1),true);
  } else if (key==="left" || key==="right") {
    if (audio.duration) audio.currentTime = Math.min(audio.duration,Math.max(0,audio.currentTime+(key==="left"?-10:10)));
  } else if (key==="up" || key==="down") {
    cursor = (cursor+(key==="up"?-1:1)+tracks.length)%tracks.length;
    queue.hidden = false;
  } else if (key==="y" || key==="select") {
    cursor = current;
    queue.hidden = !queue.hidden;
  } else if (key==="x") audio.loop = !audio.loop;
  else if (key==="b") {
    if (queue.hidden) audio.pause();
    queue.hidden = true;
  }
  select("#info").hidden = !queue.hidden;
  render();
}

function frame(time) {
  if (controls) {
    const state = controls.poll();
    if (controls.active()) state.presses.forEach((pressed,index) => {
      if (pressed) action(controls.names[index]);
    });
    else if (!audio.paused) audio.pause();
  }
  if (time - lastFrame >= 33 && (!audio.paused || lastFrame===0)) {
    lastFrame = time;
    if (analyzer) analyzer.getByteFrequencyData(levels);
    drawing.clearRect(0,0,480,80);
    for (let band=0; band<32; band++) {
      const height = 4+((levels?.[Math.round(1.18**band)] || 0)/255)**2*74;
      drawing.fillStyle = "hsl("+(342+band*.6)+" 91% 76%)";
      drawing.fillRect(band*15,80-height,10,height);
    }
  }
  requestAnimationFrame(frame);
}

if (!hosted) {
  select("#import").hidden = false;
  select("input[type=file]").onchange = event => {
    const incoming = [...event.target.files];
    if (!incoming.length) return;
    const start = tracks.length;
    tracks.push(...incoming.map(file => ({url:URL.createObjectURL(file),name:file.name})));
    choose(start,true);
    event.target.value="";
  };
}
buttons.forEach(button => button.onclick = () => action(button.dataset.action));
timeline.oninput = () => { if (audio.duration) audio.currentTime = timeline.value / 1000 * audio.duration; };
audio.onended = () => choose(current+1,true);
audio.ontimeupdate = audio.onloadedmetadata = updateTime;
audio.onplay = audio.onpause = render;
audio.onerror = () => { trouble = true; render(); };
choose(0,false);
requestAnimationFrame(frame);
if (hosted) {
  import(new URL("/sdk/input/1.js",location.href).href).then(({guest,TARGETS}) => {
    const pad = guest();
    controls = { names:TARGETS, poll:()=>pad.poll(), active:()=>pad.active() };
  }).catch(() => { statusLabel.textContent = localize("请刷新页面重连手柄","Reload to reconnect"); });
}
