import { createMediaEngine } from './media.js';

const FPS = 30;
const MAX_SOURCES = 2;
const DEMO_CLIPS = [
  { url: '/fixtures/clip-a.mkv', name: 'clip-a.mkv' },
  { url: '/fixtures/clip-b.mkv', name: 'clip-b.mkv' },
];

const elements = {
  projectName: document.querySelector('#project-name'),
  demoButton: document.querySelector('#demo-button'),
  exportButton: document.querySelector('#export-button'),
  importButton: document.querySelector('#import-button'),
  fileInput: document.querySelector('#file-input'),
  sourceCount: document.querySelector('#source-count'),
  sourceList: document.querySelector('#source-list'),
  clearButton: document.querySelector('#clear-button'),
  previewMeta: document.querySelector('#preview-meta'),
  previewSourceFrame: document.querySelector('#preview-source-frame'),
  previewCanvas: document.querySelector('#preview-canvas'),
  previewPlaceholder: document.querySelector('#preview-placeholder'),
  previewPlaceholderTitle: document.querySelector('#preview-placeholder-title'),
  previewPlaceholderNote: document.querySelector('#preview-placeholder-note'),
  previousFrameButton: document.querySelector('#previous-frame-button'),
  nextFrameButton: document.querySelector('#next-frame-button'),
  playheadInput: document.querySelector('#playhead-input'),
  playheadTimecode: document.querySelector('#playhead-timecode'),
  statusMessage: document.querySelector('#status-message'),
  exportProgress: document.querySelector('#export-progress'),
  errorMessage: document.querySelector('#error-message'),
  inspectorSource: document.querySelector('#inspector-source'),
  inspectorEmpty: document.querySelector('#inspector-empty'),
  segmentControls: document.querySelector('#segment-controls'),
  clipIn: document.querySelector('#clip-in'),
  clipOut: document.querySelector('#clip-out'),
  splitButton: document.querySelector('#split-button'),
  moveLeftButton: document.querySelector('#move-left-button'),
  moveRightButton: document.querySelector('#move-right-button'),
  deleteButton: document.querySelector('#delete-button'),
  timelineSummary: document.querySelector('#timeline-summary'),
  timelineRuler: document.querySelector('#timeline-ruler'),
  timelineTrack: document.querySelector('#timeline-track'),
  timelineEmpty: document.querySelector('#timeline-empty'),
  playheadMarker: document.querySelector('#playhead-marker'),
};

const previewBuffer = document.createElement('canvas');

let engine = null;
let engineReady = false;
let busy = false;
let busyLabel = '';
let sources = [];
let spans = [];
let currentPlan = null;
let selectedSegment = -1;
let playhead = 0;
let projectName = 'Untitled edit';
let hasRenderedFrame = false;
let previewTask = null;
let pendingPreview = null;
let errorMessage = '';

function messageOf(error) {
  return error instanceof Error ? error.message : String(error || 'Unknown error');
}

function setError(message) {
  errorMessage = message;
  elements.errorMessage.textContent = message;
  elements.errorMessage.hidden = !message;
}

function clearError() {
  errorMessage = '';
  elements.errorMessage.textContent = '';
  elements.errorMessage.hidden = true;
}

function formatTimecode(frame) {
  const safeFrame = Math.max(0, Math.floor(frame));
  const frames = safeFrame % FPS;
  const totalSeconds = Math.floor(safeFrame / FPS);
  const seconds = totalSeconds % 60;
  const minutes = Math.floor(totalSeconds / 60) % 60;
  const hours = Math.floor(totalSeconds / 3600);
  return [hours, minutes, seconds, frames].map((part) => String(part).padStart(2, '0')).join(':');
}

function sourceFor(sourceId) {
  return sources.find((source) => source.id === sourceId) || null;
}

function validateSource(source) {
  if (!source || !Number.isSafeInteger(source.id) || source.id < 0) {
    throw new Error('The media engine returned a source without a valid ID.');
  }
  if (!Number.isSafeInteger(source.frameCount) || source.frameCount < 1) {
    throw new Error('The media engine returned a source with no readable frames.');
  }
  return {
    id: source.id,
    name: String(source.name || 'Untitled clip'),
    width: Number.isFinite(source.width) ? source.width : 0,
    height: Number.isFinite(source.height) ? source.height : 0,
    frameCount: source.frameCount,
  };
}

function buildPlan(nextSpans) {
  if (nextSpans.length === 0) return null;
  if (!engineReady || !engine) throw new Error('The media engine is not ready.');

  for (const span of nextSpans) {
    const source = sourceFor(span.sourceId);
    if (!source) throw new Error('A timeline segment refers to a source that is not loaded.');
    if (!Number.isSafeInteger(span.start) || !Number.isSafeInteger(span.end)
      || span.start < 0 || span.end <= span.start || span.end > source.frameCount) {
      throw new Error(`The frame range for ${source.name} is invalid.`);
    }
  }

  const plan = engine.plan(nextSpans.map(({ sourceId, start, end }) => ({ sourceId, start, end })));
  if (!plan || !Number.isSafeInteger(plan.frameCount) || plan.frameCount < 1
    || !Array.isArray(plan.segments) || plan.segments.length !== nextSpans.length) {
    throw new Error('The media engine returned an invalid timeline plan.');
  }
  if (!Number.isFinite(plan.width) || !Number.isFinite(plan.height) || plan.width <= 0 || plan.height <= 0) {
    throw new Error('The media engine returned invalid output dimensions.');
  }
  for (const segment of plan.segments) {
    if (!Number.isSafeInteger(segment.outputStart) || segment.outputStart < 0) {
      throw new Error('The media engine returned an invalid segment position.');
    }
  }
  return plan;
}

function setStatus(message) {
  elements.statusMessage.textContent = message;
}

function clearCanvas() {
  const context = elements.previewCanvas.getContext('2d');
  if (context) context.clearRect(0, 0, elements.previewCanvas.width, elements.previewCanvas.height);
  hasRenderedFrame = false;
  elements.previewPlaceholder.hidden = false;
}

function setPlaceholder(title, note) {
  elements.previewPlaceholderTitle.textContent = title;
  elements.previewPlaceholderNote.textContent = note;
  elements.previewPlaceholder.hidden = false;
}

function isCurrentPreview(request) {
  return !busy && request.plan === currentPlan && request.frameIndex === playhead;
}

async function drainPreviewQueue() {
  try {
    while (pendingPreview) {
      const request = pendingPreview;
      pendingPreview = null;
      if (!engineReady || busy || !isCurrentPreview(request)) continue;

      try {
        const result = await engine.preview(request.plan, request.frameIndex, previewBuffer);
        if (!isCurrentPreview(request)) continue;
        const canvas = elements.previewCanvas;
        if (canvas.width !== previewBuffer.width || canvas.height !== previewBuffer.height) {
          canvas.width = previewBuffer.width;
          canvas.height = previewBuffer.height;
        }
        canvas.getContext('2d').drawImage(previewBuffer, 0, 0);
        hasRenderedFrame = true;
        elements.previewPlaceholder.hidden = true;
        const source = sourceFor(result?.sourceId);
        const sourceFrame = Number.isSafeInteger(result?.sourceFrame) ? result.sourceFrame : null;
        elements.previewSourceFrame.textContent = source && sourceFrame !== null
          ? `${source.name} / ${formatTimecode(sourceFrame)}`
          : 'Frame ready';
        setStatus(`Previewing frame ${request.frameIndex + 1} of ${request.plan.frameCount}.`);
      } catch (error) {
        if (!isCurrentPreview(request)) continue;
        setPlaceholder('Preview unavailable', 'Check the selected clip and try another frame.');
        elements.previewSourceFrame.textContent = 'Preview error';
        setError(`Could not draw frame ${request.frameIndex + 1}: ${messageOf(error)}`);
      }
    }
  } finally {
    previewTask = null;
    if (pendingPreview && !busy) startPreviewQueue();
  }
}

function startPreviewQueue() {
  if (previewTask || !pendingPreview || busy) return;
  previewTask = drainPreviewQueue();
}

function requestPreview() {
  if (!engineReady || !currentPlan || busy) return;
  pendingPreview = { plan: currentPlan, frameIndex: playhead };
  startPreviewQueue();
}

async function beginBusy(label) {
  busy = true;
  busyLabel = label;
  pendingPreview = null;
  render();
  if (previewTask) await previewTask;
}

function endBusy() {
  busy = false;
  busyLabel = '';
  render();
  requestPreview();
}

function selectedSpan() {
  return selectedSegment >= 0 && selectedSegment < spans.length ? spans[selectedSegment] : null;
}

function selectedPlanSegment() {
  return currentPlan && selectedSegment >= 0 ? currentPlan.segments[selectedSegment] || null : null;
}

function canSplitSelected() {
  const span = selectedSpan();
  const planSegment = selectedPlanSegment();
  if (!span || !planSegment) return false;
  const segmentEnd = planSegment.outputStart + (span.end - span.start);
  return playhead > planSegment.outputStart && playhead < segmentEnd;
}

function renderSourceList() {
  elements.sourceList.replaceChildren();
  if (sources.length === 0) {
    const empty = document.createElement('li');
    empty.className = 'source-empty';
    empty.textContent = 'No clips imported yet.';
    elements.sourceList.append(empty);
    return;
  }

  for (const source of sources) {
    const item = document.createElement('li');
    item.className = 'source-item';

    const main = document.createElement('div');
    main.className = 'source-item-main';
    const icon = document.createElement('span');
    icon.className = 'source-icon';
    icon.setAttribute('aria-hidden', 'true');
    icon.textContent = 'MKV';

    const details = document.createElement('div');
    details.className = 'source-details';
    const name = document.createElement('p');
    name.className = 'source-name';
    name.textContent = source.name;
    name.title = source.name;
    const meta = document.createElement('p');
    meta.className = 'source-meta';
    meta.textContent = `${source.width} × ${source.height} / ${source.frameCount} frames`;
    details.append(name, meta);
    main.append(icon, details);

    const addButton = document.createElement('button');
    addButton.className = 'button button-add-source';
    addButton.type = 'button';
    addButton.textContent = 'Add to timeline';
    addButton.setAttribute('aria-label', `Add ${source.name} to the timeline`);
    addButton.disabled = busy || !engineReady;
    addButton.addEventListener('click', () => addSourceToTimeline(source.id));

    item.append(main, addButton);
    elements.sourceList.append(item);
  }
}

function updateTimelineTrack() {
  if (elements.timelineTrack.children.length !== spans.length) {
    elements.timelineTrack.replaceChildren();
    for (let index = 0; index < spans.length; index += 1) {
      const button = document.createElement('button');
      button.className = 'timeline-segment';
      button.type = 'button';
      button.dataset.segmentIndex = String(index);
      button.setAttribute('aria-pressed', 'false');
      button.addEventListener('click', (event) => {
        const indexToSelect = Number(event.currentTarget.dataset.segmentIndex);
        selectSegment(indexToSelect);
      });
      const name = document.createElement('span');
      name.className = 'timeline-segment-name';
      const range = document.createElement('span');
      range.className = 'timeline-segment-range';
      button.append(name, range);
      elements.timelineTrack.append(button);
    }
  }

  spans.forEach((span, index) => {
    const button = elements.timelineTrack.children[index];
    const source = sourceFor(span.sourceId);
    button.dataset.segmentIndex = String(index);
    button.setAttribute('aria-pressed', String(index === selectedSegment));
    button.setAttribute('aria-label', `${source?.name || 'Clip'}, source frames ${span.start} to ${span.end}, out frame exclusive`);
    button.title = `${source?.name || 'Clip'} / frames ${span.start}–${span.end} (out exclusive)`;
    button.style.flexGrow = String(span.end - span.start);
    button.children[0].textContent = source?.name || 'Clip';
    button.children[1].textContent = `${formatTimecode(span.start)} – ${formatTimecode(span.end)}`;
  });
}

function renderInspector() {
  const span = selectedSpan();
  const source = span ? sourceFor(span.sourceId) : null;
  const hasSelection = Boolean(span && source);
  elements.inspectorEmpty.hidden = hasSelection;
  elements.segmentControls.hidden = !hasSelection;
  elements.inspectorSource.textContent = hasSelection ? source.name : 'No segment selected';
  elements.clipIn.disabled = !hasSelection || busy;
  elements.clipOut.disabled = !hasSelection || busy;
  if (!hasSelection) return;

  elements.clipIn.value = String(span.start);
  elements.clipIn.min = '0';
  elements.clipIn.max = String(span.end - 1);
  elements.clipOut.value = String(span.end);
  elements.clipOut.min = String(span.start + 1);
  elements.clipOut.max = String(source.frameCount);
  elements.splitButton.disabled = busy || !canSplitSelected();
  elements.moveLeftButton.disabled = busy || selectedSegment <= 0;
  elements.moveRightButton.disabled = busy || selectedSegment >= spans.length - 1;
  elements.deleteButton.disabled = busy;
}

function formatTimelineTick(frame) {
  const totalSeconds = Math.floor(frame / FPS);
  const seconds = totalSeconds % 60;
  const minutes = Math.floor(totalSeconds / 60);
  return `${String(minutes).padStart(2, '0')}:${String(seconds).padStart(2, '0')}`;
}

function renderTimelineRuler() {
  const frameCount = currentPlan?.frameCount || 0;
  const frames = [0];
  if (frameCount > 0) {
    const interval = Math.max(FPS, Math.ceil(frameCount / (FPS * 4)) * FPS);
    for (let frame = interval; frame < frameCount; frame += interval) frames.push(frame);
    if (frameCount >= FPS) frames.push(frameCount);
  }

  const uniqueTicks = frames.filter((frame, index) => (
    index === 0 || formatTimelineTick(frame) !== formatTimelineTick(frames[index - 1])
  ));
  elements.timelineRuler.replaceChildren();
  for (const frame of uniqueTicks) {
    const tick = document.createElement('span');
    tick.textContent = formatTimelineTick(frame);
    tick.style.left = `${frameCount ? (frame / frameCount) * 100 : 0}%`;
    elements.timelineRuler.append(tick);
  }
}

function renderTransport() {
  const hasPlan = Boolean(currentPlan);
  elements.playheadInput.max = String(hasPlan ? currentPlan.frameCount - 1 : 0);
  elements.playheadInput.value = String(hasPlan ? Math.min(playhead, currentPlan.frameCount - 1) : 0);
  elements.playheadInput.disabled = !hasPlan || busy;
  elements.playheadTimecode.textContent = formatTimecode(playhead);
  elements.previousFrameButton.disabled = !hasPlan || busy || playhead <= 0;
  elements.nextFrameButton.disabled = !hasPlan || busy || playhead >= currentPlan.frameCount - 1;
}

function render() {
  elements.projectName.textContent = projectName;
  elements.sourceCount.textContent = `${sources.length} / ${MAX_SOURCES}`;
  elements.sourceCount.setAttribute('aria-label', `${sources.length} of ${MAX_SOURCES} sources imported`);
  renderSourceList();

  const hasPlan = Boolean(currentPlan);
  elements.previewMeta.textContent = hasPlan
    ? `${currentPlan.width} × ${currentPlan.height} / ${currentPlan.frameCount} frames`
    : engineReady ? 'Waiting for clips' : 'Media engine unavailable';
  renderTransport();

  elements.demoButton.disabled = !engineReady || busy;
  elements.importButton.disabled = !engineReady || busy || sources.length >= MAX_SOURCES;
  elements.fileInput.disabled = !engineReady || busy || sources.length >= MAX_SOURCES;
  elements.clearButton.disabled = !engineReady || busy || (sources.length === 0 && spans.length === 0);
  elements.exportButton.disabled = !hasPlan || busy;
  elements.exportButton.setAttribute('aria-label', busy && busyLabel === 'Exporting video'
    ? 'Exporting Matroska video'
    : 'Export timeline as Matroska video');

  updateTimelineTrack();
  elements.timelineTrack.hidden = spans.length === 0;
  elements.timelineEmpty.hidden = spans.length > 0;
  elements.timelineSummary.textContent = hasPlan
    ? `${spans.length} ${spans.length === 1 ? 'segment' : 'segments'} / ${currentPlan.frameCount} frames / ${formatTimecode(currentPlan.frameCount)}`
    : 'Add a clip to start editing.';
  renderTimelineRuler();
  if (hasPlan) {
    const percentage = Math.min(100, (playhead / currentPlan.frameCount) * 100);
    elements.playheadMarker.style.left = `${percentage}%`;
    elements.playheadMarker.hidden = false;
  } else {
    elements.playheadMarker.hidden = true;
  }

  renderInspector();
  elements.exportProgress.hidden = !(busy && busyLabel === 'Exporting video');
  if (busy && busyLabel) setStatus(`${busyLabel}…`);
  elements.errorMessage.textContent = errorMessage;
  elements.errorMessage.hidden = !errorMessage;
}

function setTimeline(nextSpans, nextSelectedSegment, nextPlayhead, status = '') {
  let nextPlan;
  try {
    nextPlan = buildPlan(nextSpans);
  } catch (error) {
    setError(messageOf(error));
    render();
    return false;
  }

  spans = nextSpans.map((span) => ({ ...span }));
  currentPlan = nextPlan;
  selectedSegment = spans.length === 0
    ? -1
    : Math.max(0, Math.min(nextSelectedSegment, spans.length - 1));
  playhead = currentPlan
    ? Math.max(0, Math.min(nextPlayhead, currentPlan.frameCount - 1))
    : 0;
  clearError();
  render();
  if (status) setStatus(status);
  if (currentPlan) requestPreview();
  else {
    elements.previewSourceFrame.textContent = '—';
    setPlaceholder('No timeline yet', 'Import an MKV clip or load the demo to begin.');
    clearCanvas();
  }
  return true;
}

function selectSegment(index) {
  if (busy || !Number.isInteger(index) || index < 0 || index >= spans.length) return;
  selectedSegment = index;
  const outputSegment = currentPlan?.segments[index];
  if (outputSegment) playhead = outputSegment.outputStart;
  clearError();
  render();
  requestPreview();
}

function addSourceToTimeline(sourceId) {
  if (busy) return;
  const source = sourceFor(sourceId);
  if (!source) {
    setError('That source is no longer available.');
    return;
  }
  const nextSpans = [...spans, { sourceId: source.id, start: 0, end: source.frameCount }];
  const nextPlayhead = currentPlan?.frameCount || 0;
  setTimeline(nextSpans, nextSpans.length - 1, nextPlayhead, `Added ${source.name} to the timeline.`);
}

function updateSelectedRange(field, rawValue) {
  const span = selectedSpan();
  if (!span || busy) return;
  const value = Number(rawValue);
  if (!Number.isSafeInteger(value)) {
    setError(`${field === 'start' ? 'In' : 'Out'} frame must be a whole number.`);
    renderInspector();
    return;
  }

  const source = sourceFor(span.sourceId);
  const candidate = { ...span, [field]: value };
  if (field === 'start' && (value < 0 || value >= span.end)) {
    setError('In frame must be between 0 and the out frame minus 1.');
    renderInspector();
    return;
  }
  if (field === 'end' && (!source || value <= span.start || value > source.frameCount)) {
    setError(`Out frame must be greater than ${span.start} and no greater than the source length.`);
    renderInspector();
    return;
  }

  const nextSpans = spans.map((item, index) => index === selectedSegment ? candidate : { ...item });
  const outputStart = currentPlan?.segments[selectedSegment]?.outputStart || 0;
  setTimeline(nextSpans, selectedSegment, outputStart, 'Updated the selected frame range.');
}

function splitSelected() {
  const span = selectedSpan();
  const outputSegment = selectedPlanSegment();
  if (!span || !outputSegment || !canSplitSelected() || busy) return;
  const sourceSplit = span.start + (playhead - outputSegment.outputStart);
  const first = { sourceId: span.sourceId, start: span.start, end: sourceSplit };
  const second = { sourceId: span.sourceId, start: sourceSplit, end: span.end };
  const nextSpans = [...spans.slice(0, selectedSegment), first, second, ...spans.slice(selectedSegment + 1)];
  setTimeline(nextSpans, selectedSegment + 1, playhead, `Split ${sourceFor(span.sourceId)?.name || 'the segment'} at frame ${sourceSplit}.`);
}

function moveSelected(direction) {
  if (!selectedSpan() || busy) return;
  const target = selectedSegment + direction;
  if (target < 0 || target >= spans.length) return;
  const nextSpans = spans.map((span) => ({ ...span }));
  [nextSpans[selectedSegment], nextSpans[target]] = [nextSpans[target], nextSpans[selectedSegment]];
  const plan = buildPlan(nextSpans);
  setTimeline(nextSpans, target, plan.segments[target].outputStart, `Moved segment ${direction < 0 ? 'left' : 'right'}.`);
}

function deleteSelected() {
  if (!selectedSpan() || busy) return;
  const nextSpans = spans.filter((_, index) => index !== selectedSegment);
  const nextSelected = Math.min(selectedSegment, nextSpans.length - 1);
  const targetPlayhead = nextSpans.length > 0
    ? currentPlan?.segments[Math.max(0, nextSelected)]?.outputStart || 0
    : 0;
  setTimeline(nextSpans, nextSelected, targetPlayhead, 'Deleted the selected segment.');
}

function setPlayhead(frame) {
  if (!currentPlan || busy) return;
  playhead = Math.max(0, Math.min(Math.round(frame), currentPlan.frameCount - 1));
  renderTransport();
  const percentage = Math.min(100, (playhead / currentPlan.frameCount) * 100);
  elements.playheadMarker.style.left = `${percentage}%`;
  renderInspector();
  requestPreview();
}

async function importFiles(fileList) {
  const files = Array.from(fileList || []);
  if (files.length === 0) return;
  const remaining = MAX_SOURCES - sources.length;
  if (files.some((file) => !file.name.toLowerCase().endsWith('.mkv'))) {
    setError('Choose MKV files only.');
    return;
  }
  if (files.length > remaining) {
    setError(`This project has room for ${remaining} more ${remaining === 1 ? 'source' : 'sources'}.`);
    return;
  }

  clearError();
  await beginBusy('Importing clips');
  let importedCount = 0;
  try {
    for (const file of files) {
      const source = validateSource(await engine.importClip(file));
      sources.push(source);
      importedCount += 1;
      render();
      const nextSpans = [...spans, { sourceId: source.id, start: 0, end: source.frameCount }];
      const nextPlan = buildPlan(nextSpans);
      spans = nextSpans;
      currentPlan = nextPlan;
      selectedSegment = spans.length - 1;
      playhead = currentPlan.frameCount - (source.frameCount || 1);
      render();
    }
    projectName = 'Untitled edit';
    clearError();
    setStatus(`Imported ${importedCount} ${importedCount === 1 ? 'clip' : 'clips'} and added ${importedCount === 1 ? 'it' : 'them'} to the timeline.`);
  } catch (error) {
    setError(`Import failed: ${messageOf(error)}`);
    setStatus(importedCount > 0 ? 'Some clips were imported.' : 'No clips were imported.');
  } finally {
    elements.fileInput.value = '';
    endBusy();
  }
}

async function fetchDemoFiles() {
  return Promise.all(DEMO_CLIPS.map(async ({ url, name }) => {
    const response = await fetch(url);
    if (!response.ok) throw new Error(`Could not fetch ${name} (HTTP ${response.status}).`);
    const blob = await response.blob();
    if (blob.size === 0) throw new Error(`${name} is empty.`);
    return new File([blob], name, { type: blob.type || 'video/x-matroska' });
  }));
}

async function loadDemo() {
  if (busy || !engineReady) return;
  if ((sources.length > 0 || spans.length > 0)
    && !window.confirm('Loading the demo replaces the current sources and timeline. Continue?')) return;

  clearError();
  await beginBusy('Loading demo clips');
  try {
    const files = await fetchDemoFiles();
    engine.clear();
    sources = [];
    spans = [];
    currentPlan = null;
    selectedSegment = -1;
    playhead = 0;
    clearCanvas();
    render();

    const first = validateSource(await engine.importClip(files[0]));
    sources.push(first);
    const second = validateSource(await engine.importClip(files[1]));
    sources.push(second);
    const demoSpans = [
      { sourceId: first.id, start: 30, end: 120 },
      { sourceId: second.id, start: 0, end: 30 },
    ];
    const demoPlan = buildPlan(demoSpans);
    spans = demoSpans;
    currentPlan = demoPlan;
    selectedSegment = 0;
    playhead = 0;
    projectName = 'Two clip demo';
    clearError();
    render();
    setStatus('Loaded the demo timeline with clip A followed by clip B.');
  } catch (error) {
    try {
      engine.clear();
    } catch {
      // Keep the import error as the useful failure for the user.
    }
    sources = [];
    spans = [];
    currentPlan = null;
    selectedSegment = -1;
    playhead = 0;
    projectName = 'Untitled edit';
    clearCanvas();
    setError(`Could not load the demo: ${messageOf(error)}`);
    setStatus('Demo unavailable. Check the local fixtures and try again.');
  } finally {
    endBusy();
  }
}

async function clearProject() {
  if (busy || !engineReady || (sources.length === 0 && spans.length === 0)) return;
  if (!window.confirm('Clear all sources and timeline segments?')) return;
  await beginBusy('Clearing project');
  try {
    engine.clear();
    sources = [];
    spans = [];
    currentPlan = null;
    selectedSegment = -1;
    playhead = 0;
    projectName = 'Untitled edit';
    clearError();
    clearCanvas();
    elements.previewSourceFrame.textContent = '—';
    render();
    setStatus('Project cleared.');
  } catch (error) {
    setError(`Could not clear the project: ${messageOf(error)}`);
  } finally {
    endBusy();
  }
}

function updateExportProgress(fraction) {
  const value = Number.isFinite(fraction) ? Math.max(0, Math.min(1, fraction)) : 0;
  elements.exportProgress.value = value;
  elements.exportProgress.setAttribute('aria-valuetext', `${Math.round(value * 100)} percent`);
  setStatus(`Exporting Matroska video: ${Math.round(value * 100)}%.`);
}

async function exportTimeline() {
  if (busy || !currentPlan || !engineReady) return;
  let plan;
  try {
    plan = buildPlan(spans);
  } catch (error) {
    setError(`Export stopped: ${messageOf(error)}`);
    return;
  }

  clearError();
  elements.exportProgress.value = 0;
  await beginBusy('Exporting video');
  try {
    const blob = await engine.export(plan, updateExportProgress);
    if (!(blob instanceof Blob) || blob.size === 0) throw new Error('The media engine returned an empty export.');
    const objectUrl = URL.createObjectURL(blob);
    const download = document.createElement('a');
    download.href = objectUrl;
    download.download = 'spliceworks-export.mkv';
    download.hidden = true;
    document.body.append(download);
    download.click();
    download.remove();
    window.setTimeout(() => URL.revokeObjectURL(objectUrl), 60_000);
    clearError();
    setStatus('Export ready. Downloaded spliceworks-export.mkv.');
  } catch (error) {
    setError(`Export failed: ${messageOf(error)}`);
    setStatus('Export did not finish. The timeline is unchanged.');
  } finally {
    endBusy();
  }
}

elements.importButton.addEventListener('click', () => elements.fileInput.click());
elements.fileInput.addEventListener('change', (event) => importFiles(event.currentTarget.files));
elements.demoButton.addEventListener('click', loadDemo);
elements.clearButton.addEventListener('click', clearProject);
elements.exportButton.addEventListener('click', exportTimeline);
elements.previousFrameButton.addEventListener('click', () => setPlayhead(playhead - 1));
elements.nextFrameButton.addEventListener('click', () => setPlayhead(playhead + 1));
elements.playheadInput.addEventListener('input', (event) => setPlayhead(event.currentTarget.valueAsNumber));
elements.clipIn.addEventListener('change', (event) => updateSelectedRange('start', event.currentTarget.value));
elements.clipOut.addEventListener('change', (event) => updateSelectedRange('end', event.currentTarget.value));
elements.splitButton.addEventListener('click', splitSelected);
elements.moveLeftButton.addEventListener('click', () => moveSelected(-1));
elements.moveRightButton.addEventListener('click', () => moveSelected(1));
elements.deleteButton.addEventListener('click', deleteSelected);

async function start() {
  render();
  try {
    engine = await createMediaEngine();
    engineReady = true;
    clearError();
    setStatus('Ready. Import an MKV clip or load the demo.');
  } catch (error) {
    setError(`Media engine could not start: ${messageOf(error)}`);
    setStatus('The local media engine is unavailable.');
  }
  render();
}

start();
