use std::ffi::CStr;

/// Reports the CSS cursor under the pointer. This WebKit build drops that event.
///
/// Uses passive listeners and `requestAnimationFrame` coalescing so rapid
/// pointer moves do not force synchronous style recalculation per event.
///
/// WebKit computes `auto` for a plain link and picks the hand only when it
/// draws the pointer, so `auto` inside a link maps to `pointer`.
///
/// The desk forgets the cursor when the pointer leaves the page. Each
/// `mouseover` sends the cursor again, so a return to the same element
/// restores it.
pub(super) const CURSOR_SCRIPT: &CStr = c"(function(){
var last='';var target=null;var scheduled=false;
function send(name){
  if(!name||name===last)return;
  last=name;
  try{window.webkit.messageHandlers.mancer_cursor.postMessage(name);}catch(e){}
}
function isTextInput(el){
  if(el.tagName==='TEXTAREA'||el.isContentEditable)return true;
  if(el.tagName!=='INPUT')return false;
  var t=(el.type||'text').toLowerCase();
  return t==='text'||t==='search'||t==='url'||t==='email'||t==='password'||t==='tel'||t==='number';
}
function isLink(el){return !!(el.closest&&el.closest('a[href],area[href]'));}
function resolve(event){
  var el=event.target;
  if(el&&el.shadowRoot&&event.composedPath){var path=event.composedPath();if(path.length)el=path[0];}
  while(el&&el.nodeType!==1)el=el.parentElement;
  return el;
}
function flush(){
  scheduled=false;
  var el=target;
  if(!el||!el.isConnected)return;
  var view=el.ownerDocument&&el.ownerDocument.defaultView;
  if(!view)return;
  var cursor=view.getComputedStyle(el).cursor||'auto';
  cursor=cursor.slice(cursor.lastIndexOf(',')+1).trim();
  if(cursor==='auto'){send(isTextInput(el)?'text':isLink(el)?'pointer':'default');return;}
  send(cursor);
}
function onEvent(event){
  if(event.type==='mouseover')last='';
  target=resolve(event);
  if(!scheduled){scheduled=true;requestAnimationFrame(flush);}
}
var opts={capture:true,passive:true};
addEventListener('mousemove',onEvent,opts);
addEventListener('mouseover',onEvent,opts);
}());";
