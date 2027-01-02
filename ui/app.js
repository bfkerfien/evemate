const invoke = window.__TAURI__.core.invoke;
const $ = (id) => document.getElementById(id);
let dashboard = null;
let characters = [];
let corporation = null;
let settings = null;
let sessions = [];
let currentPiPlanets = [];
let currentPiPlanner = null;
let currentPiCharacterId = null;
let currentPiManualStock = [];
let assetManagerData = { assets: [], market_prices: [] };
// Register the PI action before the rest of the page initialization. This keeps
// the button responsive even if an unrelated dashboard initializer fails later.
let piSelectionWrites = Promise.resolve();
const piSyncButton = $("pi-sync-button");
piSyncButton?.addEventListener("click", async (event) => {
  event.preventDefault();
  const button = event.currentTarget;
  if (button.disabled) return;
  const original = button.textContent;
  button.disabled = true;
  button.textContent = "↻ SYNCING PI…";
  notice("PI sync started. Contacting EVE ESI for all enabled PI characters…");
  try {
    // Flush any checkbox write before syncing, then snapshot the actual checked
    // controls. The planner response can lag the UI while a selection write is
    // still in flight, so it is not a safe source of truth here.
    await piSelectionWrites;
    const selectedKeys = [...document.querySelectorAll(".pi-option-check:checked")]
      .map(checkbox => checkbox.dataset.key)
      .filter(Boolean);
    const visibleKeys = [...document.querySelectorAll(".pi-option-check")]
      .map(checkbox => checkbox.dataset.key)
      .filter(Boolean);
    for (const key of visibleKeys) {
      await invoke("set_pi_option_selected", { key, selected: selectedKeys.includes(key) });
    }
    // Persist selected recipes before the ESI refresh. The backend sync must
    // leave this file untouched; re-apply the snapshot afterward as a guard.
    const message = await invoke("sync_pi_now");
    for (const key of selectedKeys) {
      await invoke("set_pi_option_selected", { key, selected: true });
    }
    notice(message, message.toLowerCase().includes("issues"));
    await loadPi();
  } catch (error) {
    notice("PI sync failed: " + String(error), true);
  } finally {
    button.disabled = false;
    button.textContent = original;
  }
});

function esc(value) {
  return String(value ?? "").replace(/[&<>"']/g, (ch) => ({ "&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;" }[ch]));
}
function isk(value) {
  return Number(value || 0).toLocaleString("en-US", { maximumFractionDigits: 0 }) + " ISK";
}
function date(value) {
  return value ? new Date(value).toLocaleString() : "—";
}
function duration(seconds) {
  const value=Math.max(0,Number(seconds||0));
  const hours=Math.floor(value/3600), minutes=Math.floor((value%3600)/60);
  return hours+"h "+minutes+"m";
}
function notice(message, isError=false) {
  const node=$("notice"); node.textContent=message; node.classList.remove("hidden","error");
  if(isError) node.classList.add("error");
  window.scrollTo({top:0,behavior:"smooth"});
}
function clearNotice(){ $("notice").classList.add("hidden"); }

function navigate(page) {
  document.querySelectorAll(".page").forEach(node=>node.classList.remove("active"));
  document.querySelectorAll(".nav-item").forEach(node=>node.classList.toggle("active",node.dataset.page===page));
  $("page-"+page).classList.add("active");
  document.querySelectorAll(".finance-tab").forEach(tab=>tab.classList.toggle("active",tab.dataset.financePage===page));
  $("page-title").textContent=({dashboard:"Overview",finances:"Finances",assets:"Potchven Assets","asset-manager":"Asset Manager",sessions:"ISK per Hour",settings:"Settings",pi:"PI",portfolio:"Consolidated Finances"})[page];
  if(page==="portfolio") loadPortfolio().catch(e=>notice(String(e),true));
  const group=$(page==="pi"?"pi-group":"potchven-finances-group"), toggle=group?.querySelector(".nav-group-toggle");
  if(group){group.classList.add("open");toggle?.setAttribute("aria-expanded","true");}
  if(page==="finances") loadWallet();
  if(page==="assets") loadDashboard().then(renderAssets).then(loadAssetDiagnostics).catch(error=>notice(String(error),true));
  if(page==="asset-manager") loadAssetManager().catch(error=>notice("Asset Manager could not load: "+String(error),true));
  if(page==="sessions") loadSessions();
  if(page==="settings") loadSettings();
  if(page==="pi") loadPi();
}

async function loadDashboard() {
  dashboard=await invoke("get_dashboard");
  const t=dashboard.totals, a=dashboard.assets;
  const periodStart=dashboard.period_start?new Date(dashboard.period_start):new Date();
  const daysElapsed=Math.max(1,Math.floor((Date.now()-periodStart.getTime())/86400000));
  const sites=Number(t.sites_completed||0);
  $("overview-countdown").textContent=Number(dashboard.timer_days_remaining||0).toLocaleString("en-US");
  $("finance-period-start").textContent=dashboard.period_start?periodStart.toLocaleDateString("en-CA"):"—";
  $("dashboard-cards").innerHTML=[
    ["◈","Sites this period",sites.toLocaleString("en-US")],
    ["◴","Days since financial reset",daysElapsed+" days"],
    ["⌁","Average sites per day",(sites/daysElapsed).toFixed(2)],
    ["▤","Site revenue this period",isk(t.site_revenue_isk)]
  ].map(([icon,label,value],i)=>`<article class="finance-metric"><div class="finance-metric-label"><span>${icon}</span> ${esc(label)}</div><div class="finance-metric-value">${esc(value)}</div></article>`).join("");
  $("period-details").innerHTML=[
    ["Period started",dashboard.period_start?periodStart.toLocaleDateString():"—"],
    ["Telemetry on hand",Number(dashboard.telemetry_quantity||0).toLocaleString()],
    ["Telemetry added this period",Number(t.telemetry_added||0).toLocaleString()],
    ["Progress toward next site",`${Number(t.telemetry_remainder||0)} / 60 units`]
  ].map(([k,v])=>`<div class="finance-detail-row"><span>${esc(k)}</span><strong>${esc(v)}</strong></div>`).join("");
  const workers=await invoke("get_worker_states");
  const latest=workers.map(w=>w.last_success_at).filter(Boolean).sort().at(-1);
  $("finance-last-updated").textContent=latest?date(latest):"No completed finance sync recorded";
  $("worker-status").innerHTML=workers.length?workers.map(w=>`<div class="detail-row"><span>${esc(w.worker_name)}</span><strong>${w.last_error?'<span class="negative">Error</span>':esc(date(w.last_success_at))}</strong></div>`).join(""):'<div class="muted">No worker has completed a sync yet.</div>';
}
async function loadWallet(){
  const [rows,events]=await Promise.all([invoke("get_wallet_entries"),invoke("get_site_events")]);
  $("wallet-table").innerHTML=rows.length?rows.map(r=>`<tr><td>${esc(date(r.date))}</td><td>${esc(r.owner_kind)} #${esc(r.owner_id)}</td><td>${esc(r.reference_type)}</td><td>${esc(r.description)}</td><td class="number ${r.amount_isk<0?'negative':'positive'}">${esc(isk(r.amount_isk))}</td></tr>`).join(""):'<tr><td colspan="5" class="muted">No wallet journal records synchronized yet.</td></tr>';
  $("site-events-table").innerHTML=events.length?events.map(e=>`<tr><td>${esc(date(e.occurred_at))}</td><td>${Number(e.site_count||0).toLocaleString()}</td><td>${Number(e.telemetry_units||0).toLocaleString()}</td><td class="number positive">${esc(isk(e.revenue_isk))}</td><td>${esc(e.notes)}</td></tr>`).join(""):'<tr><td colspan="5" class="muted">No site events recorded yet.</td></tr>';
}
function renderAssets(){
  if(!dashboard)return;
  const a=dashboard.assets;
  $("asset-cards").innerHTML=[
    ["Character assets",isk(a.character_assets_isk)],
    ["Corporation assets",isk(a.corporation_assets_isk)],
    ["Combined Pochven assets",isk(a.grand_total_isk)]
  ].map(([k,v])=>`<div class="metric-card"><div class="metric-label">${esc(k)}</div><div class="metric-value">${esc(v)}</div></div>`).join("");
  $("assets-table").innerHTML=a.lines.length?a.lines.map(x=>`<tr><td>${esc(x.owner_name||x.owner_kind)}</td><td>${esc(x.location_name)}</td><td>${esc(x.type_name)}</td><td class="number">${Number(x.quantity).toLocaleString()}</td><td class="number">${x.price_available?esc(isk(x.unit_price_isk)):'No quote'}</td><td class="number positive">${esc(isk(x.total_value_isk))}</td></tr>`).join(""):'<tr><td colspan="6" class="muted">No qualifying Pochven assets have been synchronized or valued yet.</td></tr>';
}
$("asset-sync-button")?.addEventListener("click",async()=>{
  const button=$("asset-sync-button");
  button.disabled=true;
  try {
    notice(await invoke("sync_now"));
    await loadDashboard();
    renderAssets();
    await loadAssetDiagnostics();
  } catch(error) {
    notice("Asset sync failed: "+String(error),true);
  } finally {
    button.disabled=false;
  }
});
async function loadAssetManager(){
  assetManagerData=await invoke("get_asset_manager_data");
  const d=await invoke("get_asset_sync_diagnostics");
  $("asset-manager-status").textContent=d.last_error?"Sync warning: "+d.last_error:d.last_success_at?"Last successful sync: "+date(d.last_success_at):"No successful asset sync recorded.";
  $("asset-manager-status").classList.toggle("negative",!!d.last_error);
  renderAssetManager();
}
function renderAssetManager(){
  const assets=assetManagerData.assets||[];
  const prices=new Map((assetManagerData.market_prices||[]).map(p=>[Number(p.type_id),p]));
  const priced=assets.reduce((sum,a)=>{
    const p=prices.get(Number(a.type_id))?.buy_price_isk;
    return p==null?sum:sum+Number(a.quantity||0)*Number(p);
  },0);
  const pricedRows=assets.filter(a=>prices.get(Number(a.type_id))?.buy_price_isk!=null).length;
  const totalVolume=assets.reduce((sum,a)=>sum+Math.max(0,Number(a.volume_m3||0))*Math.max(0,Number(a.quantity||0)),0);
  const owners=new Set(assets.map(a=>a.owner_kind+":"+a.owner_id));
  const types=new Set(assets.map(a=>Number(a.type_id)));
  $("asset-manager-cards").innerHTML=[
    ["Asset records",assets.length.toLocaleString()],
    ["Owners tracked",owners.size.toLocaleString()],
    ["Unique item types",types.size.toLocaleString()],
    ["Total volume",totalVolume.toLocaleString(undefined,{maximumFractionDigits:1})+" m³"],
    ["Estimated Jita buy value",isk(priced)]
  ].map(([label,value])=>'<div class="metric-card"><div class="metric-label">'+esc(label)+'</div><div class="metric-value">'+esc(value)+'</div></div>').join("");
  const query=String($("asset-manager-search").value||"").trim().toLowerCase();
  const ownerFilter=$("asset-manager-owner").value;
  const sort=$("asset-manager-sort").value;
  let rows=assets.filter(a=>{
    if(ownerFilter!=="all"&&String(a.owner_kind).toLowerCase()!==ownerFilter)return false;
    if(!query)return true;
    return [a.owner_name,a.owner_kind,a.type_name,a.type_id,a.location_name,a.root_location_name,a.location_flag,a.location_type,a.root_region_id].some(v=>String(v??"").toLowerCase().includes(query));
  }).map(a=>{
    const price=prices.get(Number(a.type_id))?.buy_price_isk;
    return {...a,unit_price:price==null?null:Number(price),total_value:price==null?null:Number(price)*Number(a.quantity||0),total_volume:Number(a.volume_m3||0)*Number(a.quantity||0)};
  });
  rows.sort((a,b)=>{
    if(sort==="quantity")return Number(b.quantity)-Number(a.quantity);
    if(sort==="value")return (b.total_value??-1)-(a.total_value??-1);
    if(sort==="volume")return b.total_volume-a.total_volume;
    if(sort==="location")return String(a.root_location_name||a.location_name).localeCompare(String(b.root_location_name||b.location_name));
    return String(a.type_name).localeCompare(String(b.type_name));
  });
  $("asset-manager-count").textContent=rows.length.toLocaleString()+" of "+assets.length.toLocaleString()+" asset records · "+pricedRows.toLocaleString()+" records have Jita buy quotes";
  const group=$("asset-manager-group").value;
  const groupKey=a=>group==="location"?[a.owner_name||a.owner_kind,a.root_location_name||a.location_name||"Unknown location",a.type_name||("Type "+a.type_id)].join(" / "):group==="owner"?[a.owner_name||a.owner_kind,a.type_name].join(" / "):group==="type"?[a.type_name,a.owner_name||a.owner_kind,a.root_location_name||a.location_name].join(" / "):"";
  const body=[];
  let previous="";
  for(const a of rows){
    const key=groupKey(a);
    if(group!=="flat"&&key!==previous){
      const label=group==="location"?[a.owner_name||a.owner_kind,a.root_location_name||a.location_name||"Unknown location",a.type_name].join(" · "):group==="owner"?[a.owner_name||a.owner_kind,a.type_name].join(" · "):[a.type_name,a.owner_name||a.owner_kind,a.root_location_name||a.location_name].join(" · ");
      body.push('<tr class="asset-group-row"><td colspan="8">'+esc(label)+'</td></tr>');
      previous=key;
    }
    body.push('<tr><td>'+esc(a.owner_name||a.owner_kind)+'<br><span class="muted">'+esc(a.owner_kind)+' · '+esc(a.owner_id)+'</span></td><td>'+esc(a.root_location_name||a.location_name||"Unknown location")+'<br><span class="muted">'+esc(a.location_type||"")+'</span></td><td>'+esc(a.type_name||("Type "+a.type_id))+'<br><span class="muted">Type ID '+Number(a.type_id)+' · Item '+esc(a.item_id)+'</span></td><td>'+esc(a.location_flag||"—")+'</td><td class="number">'+Number(a.quantity||0).toLocaleString()+'</td><td class="number">'+a.total_volume.toLocaleString(undefined,{maximumFractionDigits:2})+'</td><td class="number">'+(a.unit_price==null?"No quote":esc(isk(a.unit_price)))+'</td><td class="number">'+(a.total_value==null?"No quote":esc(isk(a.total_value)))+'</td></tr>');
  }
  $("asset-manager-table").innerHTML=body.length?body.join(""):'<tr><td colspan="8" class="muted">No assets match these filters. Synchronize ESI assets or clear the search.</td></tr>';
}
["asset-manager-search","asset-manager-owner","asset-manager-group","asset-manager-sort"].forEach(id=>$(id)?.addEventListener(id==="asset-manager-search"?"input":"change",renderAssetManager));
$("asset-manager-refresh")?.addEventListener("click",async()=>{
  const button=$("asset-manager-refresh");button.disabled=true;button.textContent="Syncing inventory…";
  try{notice(await invoke("sync_now"));await invoke("refresh_market_prices");await loadAssetManager();}
  catch(error){notice("Asset Manager sync failed: "+String(error),true);}
  finally{button.disabled=false;button.textContent="↻ Sync inventory";}
});
function exportAssetManagerCsv(){
  const table=$("asset-manager-table");
  const rows=[["Owner","Owner type","Owner ID","Location","Location type","Item","Type ID","Item ID","Location flag","Quantity","Unit volume m3","Total volume m3","Jita buy ISK","Estimated value ISK"]];
  const prices=new Map((assetManagerData.market_prices||[]).map(p=>[Number(p.type_id),p]));
  const q=String($("asset-manager-search").value||"").trim().toLowerCase(), owner=$("asset-manager-owner").value;
  const filtered=(assetManagerData.assets||[]).filter(a=>(owner==="all"||a.owner_kind===owner)&&(!q||[a.owner_name,a.owner_kind,a.type_name,a.type_id,a.location_name,a.root_location_name,a.location_flag,a.location_type].some(v=>String(v??"").toLowerCase().includes(q))));
  for(const a of filtered){const price=prices.get(Number(a.type_id))?.buy_price_isk;rows.push([a.owner_name,a.owner_kind,a.owner_id,a.root_location_name||a.location_name,a.location_type,a.type_name,a.type_id,a.item_id,a.location_flag,a.quantity,a.volume_m3,Number(a.volume_m3||0)*Number(a.quantity||0),price??"",price==null?"":Number(price)*Number(a.quantity||0)]);}
  const cell=value=>{let s=String(value??"");if(/^[=+@\\-]/.test(s))s="'"+s;return '"'+s.replace(/"/g,'""')+'"';};
  const csv=rows.map(row=>row.map(cell).join(",")).join("\r\n");
  const url=URL.createObjectURL(new Blob([csv],{type:"text/csv;charset=utf-8;"}));
  const link=document.createElement("a");link.href=url;link.download="eve-mate-assets.csv";document.body.appendChild(link);link.click();link.remove();URL.revokeObjectURL(url);
}
$("asset-manager-export")?.addEventListener("click",exportAssetManagerCsv);
async function loadAssetDiagnostics(){
  const d=await invoke("get_asset_sync_diagnostics");
  const status=d.last_error?"Last sync reported errors: "+d.last_error:
    d.last_success_at?"Last successful sync: "+date(d.last_success_at):"No successful asset sync recorded.";
  $("asset-sync-status").textContent=status+" Stored assets: "+Number(d.total_assets||0).toLocaleString()+
    "; region-resolved: "+Number(d.assets_with_region||0).toLocaleString()+
    "; Pochven: "+Number(d.pochven_assets||0).toLocaleString()+
    "; unresolved: "+Number(d.assets_without_region||0).toLocaleString()+".";
  $("asset-sync-status").classList.toggle("negative",!!d.last_error);
}
async function loadSessions(){
  sessions=await invoke("get_sessions");
  const active=sessions.find(s=>!s.stopped_at);
  $("session-state").textContent=active?"Session running":"No active session";
  $("start-session").disabled=!!active;
  $("stop-session").disabled=!active;
  $("sessions-table").innerHTML=sessions.length?sessions.map(s=>`<tr><td>${esc(date(s.started_at))}</td><td>${esc(date(s.stopped_at))}</td><td class="number">${esc(duration(s.duration_seconds))}</td><td class="number">${Number(s.corp_ticks_count||0)} · ${esc(isk(s.payout_isk))}</td><td class="number">${Number(s.telemetry_units||0).toLocaleString()} · ${esc(isk(s.telemetry_value_isk))}</td><td class="number negative">${esc(isk(s.expenses_isk))}</td><td class="number">${esc(isk(s.net_isk))}</td><td class="number positive">${esc(isk(s.isk_per_hour))}</td></tr>`).join(""):'<tr><td colspan="8" class="muted">No sessions recorded.</td></tr>';
  const days=["Sunday","Monday","Tuesday","Wednesday","Thursday","Friday","Saturday"];
  const totals=days.map(()=>({seconds:0,net:0,count:0}));
  for(const s of sessions){
    if(!s.stopped_at||!s.started_at)continue;
    const start=new Date(s.started_at),day=start.getDay(),seconds=Math.max(0,Number(s.duration_seconds||0));
    if(!Number.isFinite(start.getTime())||seconds===0)continue;
    totals[day].seconds+=seconds;totals[day].net+=Number(s.net_isk||0);totals[day].count++;
  }
  const values=totals.map(x=>x.seconds?Math.round(x.net*3600/x.seconds):0),max=Math.max(1,...values.map(Math.abs));
  $("weekday-performance").innerHTML=days.map((day,i)=>{
    const width=Math.max(0,Math.abs(values[i])/max*100);
    return `<div class="weekday-row"><strong>${day}</strong><div class="weekday-track"><div class="weekday-bar" style="width:${width}%"></div></div><strong class="weekday-value">${esc(isk(values[i]))} ISK/hr</strong><small>${totals[i].count} ${totals[i].count===1?"session":"sessions"}</small></div>`;
  }).join("");
}

async function loadPortfolio(){
  const data=await invoke("get_portfolio_dashboard");
  const p=data.portfolio;
  $("portfolio-metrics").innerHTML=[
    ["TOTAL PORTFOLIO NET WORTH",p.grand_total_isk],
    ["CHARACTER ASSETS",p.character_assets_isk],
    ["CHARACTER WALLET BALANCES",p.character_cash_isk],
    ["CORPORATION ASSETS",p.corporation_assets_isk],
    ["CORPORATION WALLETS",p.corporation_cash_isk],
    ["MONTHLY CHANGE",data.monthly_change_isk]
  ].map(([label,value])=>`<div class="metric-card"><span>${esc(label)}</span><strong>${esc(isk(value))}</strong></div>`).join("");
  $("portfolio-transactions").innerHTML=data.wallet_entries.map(e=>`<tr><td>${esc(date(e.date))}</td><td>${esc(e.owner_kind==="corporation"?"Corporation":(data.characters.find(c=>c.character_id===e.owner_id)?.name||e.owner_id))}</td><td>${e.wallet_division? "Division "+e.wallet_division:"Character wallet"}</td><td>${esc(e.reference_type||e.description)}</td><td>${esc(isk(e.amount_isk))}</td><td>${esc(isk(e.balance_isk))}</td></tr>`).join("")||'<tr><td colspan="6" class="muted">No wallet transactions have synced yet.</td></tr>';
  const monthMap={};
  for(const snap of data.daily_snapshots){const key=String(snap.date).slice(0,7);if(!monthMap[key])monthMap[key]={first:snap,last:snap};else monthMap[key].last=snap;}
  $("portfolio-monthly-history").innerHTML=Object.entries(monthMap).sort((a,b)=>b[0].localeCompare(a[0])).map(([month,values])=>{const change=Number(values.last.total_isk||0)-Number(values.first.total_isk||0);return `<div class="detail-row"><span>${esc(month)} · ${esc(isk(values.first.total_isk))} → ${esc(isk(values.last.total_isk))}</span><strong class="${change<0?"negative":"positive"}">${esc(isk(change))}</strong></div>`;}).join("")||'<p class="muted">Monthly history will build as daily snapshots are recorded.</p>';
  $("portfolio-history").innerHTML=`<div class="detail-row"><span>Month opening net worth (first recorded snapshot)</span><strong>${esc(isk(data.monthly_start_isk))}</strong></div><div class="detail-row"><span>Monthly net-worth change</span><strong class="${data.monthly_change_isk<0?"negative":"positive"}">${esc(isk(data.monthly_change_isk))} (${Number(data.monthly_change_percent||0).toFixed(2)}%)</strong></div>`+
    data.daily_snapshots.slice(-14).reverse().map(row=>`<div class="detail-row"><span>${esc(row.date)} · daily net worth</span><strong>${esc(isk(row.total_isk))}</strong></div>`).join("");
  $("portfolio-character-list").innerHTML=data.character_summaries.map(c=>`<div class="detail-row"><span>${esc(c.name)} · ${esc(c.character_id)}<small>Assets ${esc(isk(c.assets_isk))} · Wallet ${esc(isk(c.wallet_isk))}</small></span><strong>${esc(isk(c.net_worth_isk))}</strong></div>`).join("")||'<p class="muted">No portfolio characters connected yet.</p>';
}
async function loadSettings(){
  [settings,characters,corporation]=await Promise.all([invoke("get_settings"),invoke("get_characters"),invoke("get_corporation")]);
  $("esi-client-id").value=settings.esi_client_id||"";
  $("esi-user-agent").value=settings.esi_user_agent||"";
  $("corp-id").value=corporation?.corporation_id||"";
  $("corp-name").value=corporation?.name||"";
  $("corp-director-id").value=corporation?.director_character_id||"";
  $("character-fields").innerHTML=Array.from({length:4},(_,i)=>{
    const defaults=["Ipowimo","Turaneau's Ghost","Miela Morgan","DivineReign DivineSpirit"];
    const c=characters[i]||{character_id:0,name:defaults[i],enabled:true};
    return `<div class="character-field"><label>Character ${i+1} name<input data-char-name="${i}" value="${esc(c.name||defaults[i])}"></label><label>Character ID<input data-char-id="${i}" type="number" min="1" value="${c.character_id||""}"></label><label><input data-char-enabled="${i}" type="checkbox" ${c.enabled===false?"":"checked"}> Include in Potchven Finance</label><button class="button secondary" data-connect-char="${i}">Connect EVE SSO</button></div>`;
  }).join("");
  let piCharacters=[];
  try { piCharacters=await invoke("get_pi_characters"); } catch(error) { notice(String(error),true); }
  $("pi-character-fields").innerHTML=Array.from({length:15},(_,i)=>{
    const c=piCharacters[i]||{character_id:0,name:"",enabled:true};
    return `<div class="character-field"><label>PI character ${i+1} name<input data-pi-name="${i}" value="${esc(c.name||"")}" placeholder="Character name"></label><label>Character ID<input data-pi-id="${i}" type="number" min="1" value="${c.character_id||""}" placeholder="EVE character ID"></label><label><input data-pi-enabled="${i}" type="checkbox" ${c.enabled===false?"":"checked"}> Include in PI sync</label><button class="button secondary" data-connect-pi="${i}">Connect PI EVE SSO</button></div>`;
  }).join("");
}
async function saveSettings(){
  settings.esi_client_id=$("esi-client-id").value.trim()||null;
  settings.esi_user_agent=$("esi-user-agent").value.trim();
  await invoke("save_settings",{settings});
  notice("Settings saved locally.");
}
async function saveCharacters(){
  const list=Array.from({length:4},(_,i)=>({
    character_id:Number(document.querySelector(`[data-char-id="${i}"]`).value||0),
    name:document.querySelector(`[data-char-name="${i}"]`).value.trim(),
    enabled:document.querySelector(`[data-char-enabled="${i}"]`).checked
  })).filter(c=>c.character_id>0);
  await invoke("save_characters",{characters:list});
  characters=list;
  notice("Potchven Finance character list saved (maximum four).");
}
async function savePiCharacters(){
  const piList=Array.from({length:15},(_,i)=>({
    character_id:Number(document.querySelector(`[data-pi-id="${i}"]`).value||0),
    name:document.querySelector(`[data-pi-name="${i}"]`).value.trim(),
    enabled:document.querySelector(`[data-pi-enabled="${i}"]`).checked
  })).filter(c=>c.character_id>0);
  await invoke("save_pi_characters",{characters:piList});
  notice(`PI character list saved: ${piList.length} of 15 configured.`);
}
async function syncNow(){
  clearNotice(); $("sync-button").disabled=true;
  try{notice(await invoke("sync_now"));await loadDashboard();await loadSessions();}
  catch(e){notice(String(e),true)}finally{$("sync-button").disabled=false}
}
async function refreshAll(){
  clearNotice();
  try{await loadDashboard();await loadSessions();if($("page-finances").classList.contains("active"))await loadWallet();notice("Dashboard refreshed.");}
  catch(e){notice(String(e),true)}
}

document.querySelectorAll(".nav-item").forEach(b=>b.addEventListener("click",()=>navigate(b.dataset.page)));
document.querySelectorAll(".finance-tab").forEach(b=>b.addEventListener("click",()=>{
  document.querySelectorAll(".finance-tab").forEach(tab=>tab.classList.toggle("active",tab===b));
  navigate(b.dataset.financePage);
}));
$("site-rules-open")?.addEventListener("click",()=>$("site-rules-modal").classList.remove("hidden"));
// Open external EVE reference sites through Tauri's native opener plugin.
// WebView target="_blank" links are not reliably surfaced as desktop popups.
document.querySelectorAll("[data-external-url]").forEach(button=>button.addEventListener("click",async()=>{
  const url=button.dataset.externalUrl;
  try {
    await window.__TAURI__.opener.openUrl(url);
  } catch(error) {
    notice(`Could not open external site: ${String(error)}`,true);
  }
}));
$("site-rules-close")?.addEventListener("click",()=>$("site-rules-modal").classList.add("hidden"));
$("site-rules-modal")?.addEventListener("click",e=>{if(e.target===$("site-rules-modal"))$("site-rules-modal").classList.add("hidden");});
document.querySelectorAll(".nav-group-toggle").forEach(toggle=>toggle.addEventListener("click",event=>{
  const group=event.currentTarget.closest(".nav-group");
  const open=group.classList.toggle("open");
  event.currentTarget.setAttribute("aria-expanded",String(open));
}));
$("check-updates-button")?.addEventListener("click",checkForUpdates);
$("refresh-button").addEventListener("click",refreshAll);
$("sync-button").addEventListener("click",syncNow);
$("market-refresh-button").addEventListener("click",async()=>{
  try{$("market-refresh-button").disabled=true;notice(await invoke("refresh_market_prices"));await loadDashboard();}
  catch(e){notice(String(e),true)}finally{$("market-refresh-button").disabled=false}
});

$("portfolio-refresh")?.addEventListener("click",()=>loadPortfolio().catch(e=>notice(String(e),true)));
$("portfolio-connect")?.addEventListener("click",async()=>{
  const id=Number($("portfolio-character-id").value||0);
  if(!id){notice("Enter a valid character ID.",true);return;}
  try{$("portfolio-connect").disabled=true;notice("Opening EVE SSO for consolidated portfolio tracking…");notice(await invoke("connect_portfolio_character",{characterId:id}));$("portfolio-character-id").value="";await loadPortfolio();}
  catch(e){notice(String(e),true)}finally{$("portfolio-connect").disabled=false}
});
$("save-settings").addEventListener("click",()=>saveSettings().catch(e=>notice(String(e),true)));
$("save-characters").addEventListener("click",()=>saveCharacters().catch(e=>notice(String(e),true)));
$("save-pi-characters")?.addEventListener("click",()=>savePiCharacters().catch(e=>notice(String(e),true)));
$("pi-character-fields").addEventListener("click",async(event)=>{
  const button=event.target.closest("[data-connect-pi]");
  if(!button)return;
  const index=Number(button.dataset.connectPi);
  const characterId=Number(document.querySelector(`[data-pi-id="${index}"]`).value||0);
  if(!characterId){notice("Enter the PI character ID first.",true);return;}
  try{
    button.disabled=true;notice("Opening EVE SSO for PI character…");
    const result=await invoke("connect_pi_character",{characterId});
    await loadSettings();notice(result);
  }catch(e){notice(String(e),true)}finally{button.disabled=false}
});
$("character-fields").addEventListener("click",async(event)=>{
  const button=event.target.closest("[data-connect-char]");
  if(!button)return;
  const index=Number(button.dataset.connectChar);
  const characterId=Number(document.querySelector(`[data-char-id="${index}"]`).value||0);
  if(!characterId){notice("Enter the character ID first.",true);return;}
  try{
    button.disabled=true;notice("Opening EVE SSO. Log in as the matching character...");
    const result=await invoke("connect_character",{characterId});
    await loadSettings();notice(result);
  }catch(e){notice(String(e),true)}finally{button.disabled=false}
});
$("connect-corp").addEventListener("click",async()=>{
  try {
    const directorCharacterId=Number($("corp-director-id").value||0);
    if(!directorCharacterId) throw new Error("Enter the director character ID.");
    $("connect-corp").disabled=true;
    notice("Opening EVE SSO. Complete authorization in your browser...");
    const result=await invoke("connect_corporation",{directorCharacterId});
    notice(result);
  } catch(e) { notice(String(e),true); }
  finally { $("connect-corp").disabled=false; }
});
$("save-corp").addEventListener("click",async()=>{
  try{await invoke("save_corporation",{corporation:{corporation_id:Number($("corp-id").value),name:$("corp-name").value.trim(),director_character_id:$("corp-director-id").value?Number($("corp-director-id").value):null}});notice("Corporation and director character ID saved.");}
  catch(e){notice(String(e),true)}
});
$("start-session").addEventListener("click",async()=>{
  try{await invoke("start_session");await loadSessions();notice("ISK per Hour session started. Telemetry will be entered when you stop the session.");}
  catch(e){notice(String(e),true)}
});
$("stop-session").addEventListener("click",async()=>{
  const answer=window.prompt("How many telemetry units did you deposit during this session?","0");
  if(answer===null)return;
  const telemetryUnits=Number(answer);
  if(!Number.isInteger(telemetryUnits)||telemetryUnits<0||telemetryUnits>1000000000){notice("Enter a valid whole number of telemetry units.",true);return;}
  try{const r=await invoke("stop_session",{telemetryUnits});await loadSessions();notice(`Session stopped. Initial total: ${isk(r.totals.net_isk)} ISK at ${isk(r.totals.isk_per_hour)} ISK/hour. Reconciliation continues every 15 minutes for up to 90 minutes.`);}
  catch(e){notice(String(e),true)}
});
$("force-reconcile-all").addEventListener("click",async()=>{
  try{const count=await invoke("force_reconcile_all");await loadSessions();notice(`Reconciled ${count} stopped session(s).`);}
  catch(e){notice(String(e),true)}
});
$("overview-reset-period").addEventListener("click",()=>$("reset-period").click());
$("reset-period").addEventListener("click",async()=>{
  if(!confirm("Reset the finance period and capture the current telemetry baseline? Historical records will be preserved."))return;
  try{await invoke("reset_financial_period");await loadDashboard();notice("Financial period reset. Historical records preserved.");}catch(e){notice(String(e),true)}
});
$("reset-timer").addEventListener("click",async()=>{
  try{await invoke("reset_180_day_timer");notice("180-day timer reset. Finance period unchanged.");}catch(e){notice(String(e),true)}
});
$("reset-timer-settings")?.addEventListener("click",async()=>{try{await invoke("reset_180_day_timer");await loadDashboard();notice("180-day timer reset. Finance period unchanged.");}catch(e){notice(String(e),true)}});
function setUpdateStatus(message, isError=false){
  const status=$("update-status");
  if(!status)return;
  status.textContent=message;
  status.classList.toggle("error",isError);
}
async function launchPublishedUpdate(update){
  if(!update.installer_url){
    setUpdateStatus("Newer version found, but its installer is not published.",true);
    notice(`Published EVE Mate v${update.latest_version} differs from running v${update.current_version}, but the Windows installer is not attached to the release.`,true);
    return;
  }
  setUpdateStatus(`Updating to v${update.latest_version}…`);
  notice(`Published v${update.latest_version} differs from running v${update.current_version}. Downloading and opening the installer...`);
  try {
    const result=await invoke("download_and_start_app_update",{
      installerUrl:update.installer_url,
      version:update.latest_version
    });
    setUpdateStatus(`Updating to v${update.latest_version}…`);
    notice(result);
  } catch(error) {
    const message=String(error&&error.message?error.message:error);
    setUpdateStatus("Update could not be started.",true);
    notice("Update download/launch failed: "+message,true);
  }
}
function showUpdatePrompt(update){
  $("update-prompt-version").textContent=`Running v${update.current_version} · Published v${update.latest_version}`;
  $("update-prompt-modal").classList.remove("hidden");
  $("update-prompt-yes").onclick=async()=>{
    $("update-prompt-modal").classList.add("hidden");
    await launchPublishedUpdate(update);
  };
  $("update-prompt-no").onclick=()=>{
    $("update-prompt-modal").classList.add("hidden");
    setUpdateStatus(`Update available: v${update.latest_version}`);
  };
}
async function checkForUpdates(){
  const button=$("check-updates-button");
  if(button)button.disabled=true;
  setUpdateStatus("Checking published version…");
  try{
    const update=await invoke("check_for_app_update");
    if(!update.available){
      setUpdateStatus(update.current_version===update.latest_version
        ?`Current and up to date · v${update.current_version}`
        :`Running v${update.current_version}; latest published v${update.latest_version} (no newer release)`);
      notice(update.current_version===update.latest_version
        ?`EVE Mate is current and up to date (v${update.current_version}).`
        :`Running v${update.current_version}; latest published version is v${update.latest_version}. No newer release is available.`);
      return;
    }
    await launchPublishedUpdate(update);
  }catch(error){
    const message=String(error&&error.message?error.message:error);
    setUpdateStatus("Version check failed.",true);
    notice("Published version check failed: "+message,true);
  }finally{
    if(button)button.disabled=false;
  }
}
async function checkForUpdatesAtStartup(){
  setUpdateStatus("Checking published version…");
  try{
    const update=await invoke("check_for_app_update");
    if(update.available){
      setUpdateStatus(`Update available: v${update.latest_version}`);
      showUpdatePrompt(update);
    }else{
      setUpdateStatus(update.current_version===update.latest_version
        ?`Current and up to date · v${update.current_version}`
        :`Running v${update.current_version}; latest published v${update.latest_version}`);
    }
  }catch(error){
    setUpdateStatus("Version check unavailable.",true);
    console.error("Startup published-version check failed:",error);
  }
}

function piExpiry(detail){
  const pins=Array.isArray(detail&&detail.pins)?detail.pins:[];
  const expiries=[];
  for(const pin of pins){const raw=pin.expiry_time||(pin.extractor_details&&pin.extractor_details.expiry_time);if(raw){const t=new Date(raw).getTime();if(Number.isFinite(t))expiries.push(t);}}
  return expiries.length?Math.min(...expiries):null;
}
function piCountdown(expiry){
  if(!expiry)return "No active extractor";
  const ms=expiry-Date.now();if(ms<=0)return "Expired";
  const hours=Math.floor(ms/3600000),days=Math.floor(hours/24),mins=Math.floor((ms%3600000)/60000);
  return days?days+"d "+(hours%24)+"h":hours+"h "+mins+"m";
}
function piPlanetLabel(p){const system=String(p.solar_system_name||"").trim();const type=String(p.planet_type||"").trim().toLowerCase();const planetType=type?type.charAt(0).toUpperCase()+type.slice(1):"";return [system,planetType].filter(Boolean).join(" ")||"Unknown planet";}
function renderPiPlanner(planner){
  currentPiPlanner=planner;
  const options=planner.options||[];
  const extractionMap=new Map();
  for(const row of (planner.extractions||[])){
    const key=String(row.character_id)+":"+String(row.planet_id);
    if(!extractionMap.has(key))extractionMap.set(key,[]);
    extractionMap.get(key).push(row);
  }
  const now=Date.now(), nineHours=9*3600000, twoHours=2*3600000;
  const attentionPlanets=currentPiPlanets.filter(p=>{const e=piExpiry(p.detail);return e!==null&&e-now<=nineHours;});
  $("pi-planets-table").innerHTML=attentionPlanets.length?attentionPlanets.map(p=>{
    const expiry=piExpiry(p.detail), remaining=expiry-now;
    const status=remaining<=twoHours?"Critical":"Attention";
    const extracted=extractionMap.get(String(p.character_id)+":"+String(p.planet_id))||[];
    const extractedText=extracted.length?extracted.map(row=>esc(row.type_name)+" ("+Number(row.quantity_per_hour||0).toLocaleString()+"/hr)").join("<br>"):"No active extractor";
    return '<tr><td>'+esc(p.character_name)+'</td><td>'+esc(piPlanetLabel(p))+'</td><td>'+extractedText+'</td><td>'+esc(piCountdown(expiry))+'</td><td><span class="pill">'+status+'</span></td></tr>';
  }).join(""):'<tr><td colspan="5" class="muted">No extractors require attention within the next 9 hours.</td></tr>';
  // Keep all three configured PI characters visible even when one currently
  // has zero synchronized colonies. Building tabs from planet snapshots hid
  // Miela's tab whenever her ESI sync returned no planet rows.
  const trackedPiCharacters=[
    {id:1193179227,name:"Ipowimo"},
    {id:2113434059,name:"Turaneau's Ghost"},
    {id:95319780,name:"Miela Morgan"},
    {id:90582096,name:"DivineReign DivineSpirit"}
  ].map(character=>{
    const snapshot=currentPiPlanets.find(p=>String(p.character_id)===String(character.id));
    return {...character,name:snapshot?.character_name||character.name};
  });
  const characters=trackedPiCharacters;
  if(!characters.some(c=>String(c.id)===String(currentPiCharacterId)))currentPiCharacterId=characters[0].id;
  $("pi-character-tabs").innerHTML=characters.map(c=>'<button type="button" class="finance-tab pi-character-tab '+(String(c.id)===String(currentPiCharacterId)?"active":"")+'" data-character-id="'+esc(c.id)+'">'+esc(c.name)+'</button>').join("");
  $("pi-character-tabs").querySelectorAll(".pi-character-tab").forEach(tab=>{
    tab.addEventListener("click",()=>{
      currentPiCharacterId=String(tab.dataset.characterId);
      renderPiPlanner(planner);
    });
  });
  const characterPlanets=currentPiPlanets.filter(p=>String(p.character_id)===String(currentPiCharacterId)).slice().sort((a,b)=>String(a.solar_system_name||"").localeCompare(String(b.solar_system_name||""))||String(a.planet_name||"").localeCompare(String(b.planet_name||""))||Number(a.planet_id)-Number(b.planet_id));
  const characterOptions=options.filter(o=>String(o.character_id)===String(currentPiCharacterId));
  // Project the selected recipes for this character across a 30-day month.
  // A missing quote makes the total incomplete rather than silently understating it.
  const selectedCharacterOptions=characterOptions.filter(option=>option.selected);
  const missingProfitQuote=selectedCharacterOptions.some(option=>option.estimated_profit_per_hour_isk==null);
  const monthlyProfit=selectedCharacterOptions.reduce((sum,option)=>sum+Number(option.estimated_profit_per_hour_isk||0),0)*24*30;
  // Value each selected extracted P1 at its Jita buy price, using the requested
  // 40 units/hour for 24 hours/day across a 30-day month.
  const missingExtractedQuote=selectedCharacterOptions.some(option=>option.jita_extracted_input_buy_price==null);
  const monthlyExtractedValue=selectedCharacterOptions.reduce((sum,option)=>sum+Number(option.jita_extracted_input_buy_price||0)*40*24*30,0);
  const monthlyProfitNode=$("pi-character-monthly-profit");
  if(monthlyProfitNode){
    monthlyProfitNode.innerHTML='<span class="muted">Selected production · projected 30-day profit</span> <strong class="'+(missingProfitQuote?'muted':monthlyProfit>=0?'positive':'negative')+'">'+(missingProfitQuote?'Incomplete — missing Jita quote':esc(isk(monthlyProfit)))+'</strong><br><span class="muted">Extracted P1 value · projected 30-day value</span> <strong class="'+(missingExtractedQuote?'muted':'positive')+'">'+(missingExtractedQuote?'Incomplete — missing Jita buy quote':esc(isk(monthlyExtractedValue)))+'</strong>';
  }
  const rows=[];
  for(const planet of characterPlanets){
    const planetOptions=characterOptions.filter(o=>String(o.planet_id)===String(planet.planet_id));
    rows.push('<tr class="pi-planet-heading"><td colspan="9">'+esc(piPlanetLabel(planet))+'</td></tr>');
    if(!planetOptions.length){
      rows.push('<tr><td colspan="9" class="muted">No production options available for this planet.</td></tr>');
      continue;
    }
    for(const option of planetOptions){
      const profit=option.estimated_profit_per_hour_isk;
      const profitText=profit==null?"No Jita quote":isk(profit);
      const profitClass=profit==null?"muted":profit>=0?"positive":"negative";
      rows.push('<tr><td><input type="checkbox" class="pi-option-check" data-key="'+esc(option.key)+'" '+(option.selected?"checked":"")+' aria-label="Include '+esc(option.output_name)+' on '+esc(piPlanetLabel(planet))+'"></td><td class="number">'+Number(option.facilities_assigned||0)+'</td><td>'+esc(piPlanetLabel(planet))+'</td><td>'+esc(option.output_name)+'</td><td>'+esc(option.extracted_p1_name)+'<br><span class="muted">'+(option.jita_extracted_input_buy_price==null?"No Jita buy quote":isk(option.jita_extracted_input_buy_price))+'</span><br><span class="muted">Value / hr: '+(option.estimated_extracted_input_cost_per_hour_isk==null?"No valuation":isk(option.estimated_extracted_input_cost_per_hour_isk))+'</span></td><td>'+esc(option.purchased_p1_name)+'<br><span class="muted">'+(option.jita_input_sell_price==null?"No Jita sell quote":isk(option.jita_input_sell_price))+'</span></td><td class="number">'+Number(option.output_per_hour||0).toLocaleString()+'<br><span class="muted">'+(option.jita_output_split_price==null?"No Jita split":isk(option.jita_output_split_price))+'</span></td><td class="number">'+Number(option.purchased_input_per_hour||0).toLocaleString()+'</td><td class="number '+profitClass+'">'+profitText+'</td></tr>');
    }
  }
  $("pi-options-table").innerHTML=rows.length?rows.join(""):'<tr><td colspan="9" class="muted">No planets found for this character.</td></tr>';
  const piCommodityIds=new Set();
  for(const option of options){
    piCommodityIds.add(Number(option.extracted_p1_type_id));
    piCommodityIds.add(Number(option.purchased_p1_type_id));
    piCommodityIds.add(Number(option.output_type_id));
  }
  const inventoryRows=[];
  for(const planet of characterPlanets){
    const contents=(planet.esi_inventory||planet.launchpad_inventory||[]).filter(item=>piCommodityIds.has(Number(item.type_id)));
    const total=contents.length?contents.map(item=>'<div>'+esc(item.type_name)+' <strong class="number">'+Number(item.quantity||0).toLocaleString()+'</strong></div>').join(""):'<span class="muted">No matching stock reported by ESI</span>';
    const planetOptions=options.filter(option=>Number(option.planet_id)===Number(planet.planet_id)&&option.selected);
    inventoryRows.push('<tr class="pi-planet-heading"><td colspan="5">'+esc(piPlanetLabel(planet))+'</td></tr>');
    inventoryRows.push('<tr><td colspan="5"><div class="muted">ESI pin inventory: '+total+'</div></td></tr>');
    if(!planetOptions.length){inventoryRows.push('<tr><td colspan="5" class="muted">Select a production option for this planet to track its purchased P1 countdown.</td></tr>');continue;}
    for(const option of planetOptions){
      const typeId=Number(option.purchased_p1_type_id);
      const manual=currentPiManualStock.find(row=>Number(row.character_id)===Number(planet.character_id)&&Number(row.planet_id)===Number(planet.planet_id)&&Number(row.type_id)===typeId);
      const esi=contents.find(item=>Number(item.type_id)===typeId);
      const manualQty=Number(manual?.quantity||0),esiQty=Number(esi?.quantity||0);
      const hours=(manualQty+esiQty)/240;
      const duration=hours>=24?(hours/24).toFixed(1)+' days':hours.toFixed(1)+' hours';
      inventoryRows.push('<tr><td>'+esc(option.purchased_p1_name)+'</td><td class="number">'+esiQty.toLocaleString()+'</td><td><input class="pi-manual-stock" type="number" min="0" step="1" data-character-id="'+Number(planet.character_id)+'" data-planet-id="'+Number(planet.planet_id)+'" data-type-id="'+typeId+'" data-type-name="'+esc(option.purchased_p1_name)+'" value="'+manualQty+'" aria-label="Manual Customs Office stock for '+esc(option.purchased_p1_name)+'"></td><td class="number">'+(manualQty+esiQty).toLocaleString()+'</td><td><strong>'+esc(duration)+'</strong></td></tr>');
    }
  }
  $("pi-launchpad-inventory").innerHTML=inventoryRows.length?'<table><thead><tr><th>Second P1 item</th><th class="number">ESI stock</th><th>Customs Office stock (manual)</th><th class="number">Total available</th><th>Production remaining</th></tr></thead><tbody>'+inventoryRows.join("")+'</tbody></table>':'<p class="muted">No planet snapshots available.</p>';
  $("pi-launchpad-inventory").querySelectorAll(".pi-manual-stock").forEach(input=>input.addEventListener("change",async()=>{
    const field=input; field.disabled=true;
    try{
      currentPiManualStock=await invoke("set_pi_manual_stock",{characterId:Number(field.dataset.characterId),planetId:Number(field.dataset.planetId),typeId:Number(field.dataset.typeId),typeName:field.dataset.typeName,quantity:Math.max(0,Math.floor(Number(field.value)||0))});
      notice("Customs Office stock saved for this planet.");
      renderPiPlanner(planner);
    }catch(error){notice("Could not save Customs Office stock: "+String(error),true);field.disabled=false;}
  }));
  const plannerStatus=$("pi-planner-status");
  if(plannerStatus)plannerStatus.textContent=planner.last_error|| (options.length?"Production options calculated from the latest PI and SDE data.":"");
  const shopping=new Map();
  for(const option of options.filter(row=>row.selected)){
    const key=[option.character_id,option.planet_id,option.purchased_p1_type_id].join(":");
    let line=shopping.get(key);
    if(!line){line={character_name:option.character_name,character_id:option.character_id,planet_id:option.planet_id,planet_type:option.planet_type,planet_name:option.planet_name,solar_system_name:option.solar_system_name,type_name:option.purchased_p1_name,type_id:option.purchased_p1_type_id,quantity16Days:0,jita_sell_price:option.jita_input_sell_price};shopping.set(key,line);}
    line.quantity16Days+=92160;
  }
  const lines=[...shopping.values()];
  $("pi-shopping-table").innerHTML=lines.length?lines.map(line=>{
    const cost=line.jita_sell_price==null?null:Number(line.jita_sell_price)*line.quantity16Days;
    return '<tr><td>'+esc(line.character_name)+'<br><span class="muted">'+esc([line.solar_system_name,line.planet_type].filter(Boolean).map((value,index)=>index===1?String(value).charAt(0).toUpperCase()+String(value).slice(1).toLowerCase():value).join(" "))+'</span></td><td>'+esc(line.type_name)+'</td><td class="number">'+Number(line.quantity16Days).toLocaleString()+'</td><td class="number">'+(line.jita_sell_price==null?"No quote":esc(isk(line.jita_sell_price)))+'</td><td class="number">'+(cost==null?"No quote":esc(isk(cost)))+'</td></tr>';
  }).join(""):'<tr><td colspan="5" class="muted">Select production options above to build the 16-day shopping list.</td></tr>';
}
async function loadPi(){
  const results=await Promise.all([invoke("get_pi_planets"),invoke("get_pi_sync_state"),invoke("get_pi_manual_stock")]);
  const planets=results[0],state=results[1];
  currentPiManualStock=results[2]||[];
  currentPiPlanets=planets;
  $("pi-planet-count").textContent=planets.length;
  const now=Date.now();
  const expiring=planets.filter(p=>{const e=piExpiry(p.detail);return e&&e>now&&e-now<=9*3600000;}).length;
  const expired=planets.filter(p=>{const e=piExpiry(p.detail);return e&&e<=now;}).length;
  $("pi-cards").innerHTML=[["Planets",planets.length],["Expiring within 9h",expiring],["Expired programs",expired]].map(x=>'<article class="finance-metric"><div class="finance-metric-label">'+esc(x[0])+'</div><div class="finance-metric-value">'+Number(x[1]).toLocaleString()+'</div></article>').join("");
  $("pi-last-sync").textContent=state.last_error?"Sync error":state.last_sync_at?"Synced "+date(state.last_sync_at):"Not synchronized";
  $("pi-last-sync").title=state.last_error||"";
  if(state.last_error)notice("PI sync error: "+state.last_error,true);
  try { const planner=await invoke("get_pi_planner"); renderPiPlanner(planner); }
  catch(error){$("pi-options-table").innerHTML='<tr><td colspan="9" class="muted">Planner data unavailable: '+esc(error)+'</td></tr>';notice("PI planner error: "+String(error),true);}
}
function calculateSealProfitability(){
  const read=id=>Number($(id)?.value||0);
  const supertensile=read("seal-supertensile-price");
  const nanites=read("seal-nanites-price");
  const carbon=read("seal-carbon-price");
  const output=read("seal-output-price");
  const result=$("seal-results");
  if(!result)return;
  if([supertensile,nanites,carbon,output].some(v=>!Number.isFinite(v)||v<=0)){
    result.innerHTML='<p class="muted">Enter a valid price greater than zero for all four items.</p>';
    return;
  }
  const buyFee=0.014, salesTax=0.037;
  const piCost=(4*supertensile+4*nanites)*(1+buyFee);
  const carbonCost=10*carbon;
  const materialCost=piCost+carbonCost;
  const grossRevenue=3*output;
  const netRevenue=grossRevenue*(1-salesTax);
  const profit=netRevenue-materialCost;
  const margin=netRevenue>0?(profit/netRevenue)*100:0;
  const fmt=n=>Math.round(n).toLocaleString("en-US")+" ISK";
  result.innerHTML='<div class="seal-result-grid">'+
    '<div><span>PI materials incl. buy fee</span><strong>'+fmt(piCost)+'</strong></div>'+
    '<div><span>Reinforced Carbon Fiber</span><strong>'+fmt(carbonCost)+'</strong></div>'+
    '<div><span>Total material cost / run</span><strong>'+fmt(materialCost)+'</strong></div>'+
    '<div><span>Sales after 3.7% tax</span><strong>'+fmt(netRevenue)+'</strong></div>'+
    '<div><span>Estimated profit / 3-seal run</span><strong class="'+(profit>=0?"positive":"negative")+'">'+fmt(profit)+'</strong></div>'+
    '<div><span>Estimated profit margin</span><strong class="'+(profit>=0?"positive":"negative")+'">'+margin.toFixed(2)+'%</strong></div></div>';
}
document.querySelectorAll("[data-pi-tab]").forEach(tab=>tab.addEventListener("click",()=>{
  document.querySelectorAll("[data-pi-tab]").forEach(item=>item.classList.toggle("active",item===tab));
  $("pi-tab-production").classList.toggle("hidden",tab.dataset.piTab!=="production");
  $("pi-tab-seals").classList.toggle("hidden",tab.dataset.piTab!=="seals");
}));
$("seal-calculate")?.addEventListener("click",calculateSealProfitability);
$("seal-clear")?.addEventListener("click",()=>{
  ["seal-supertensile-price","seal-nanites-price","seal-carbon-price","seal-output-price"].forEach(id=>$(id).value="");
  $("seal-results").innerHTML='<p class="muted">Enter the four Jita prices and calculate to see material cost, after-tax sales revenue and estimated profit per run.</p>';
});

$("pi-options-table")?.addEventListener("change",async event=>{
  const checkbox=event.target.closest(".pi-option-check");
  if(!checkbox)return;
  checkbox.disabled=true;
  const selected=checkbox.checked;
  try {
    const write = piSelectionWrites.then(() =>
      invoke("set_pi_option_selected",{key:checkbox.dataset.key,selected})
    );
    piSelectionWrites = write.catch(() => {});
    await write;
    const planner=await invoke("get_pi_planner");
    renderPiPlanner(planner);
  } catch(error) {
    checkbox.checked=!selected;
    notice("Could not update PI selection: "+String(error),true);
  } finally {
    checkbox.disabled=false;
  }
});

(async()=>{
  // A local data/finance error must not prevent the other startup view from loading.
  try {
    await loadDashboard();
  } catch(e) {
    notice("Dashboard could not load: "+String(e),true);
  }
  try {
    await loadSessions();
  } catch(e) {
    notice("ISK per Hour could not load: "+String(e),true);
  }
  await checkForUpdatesAtStartup();
})();

let explorationSystems = [];
let explorationSignatures = [];
let explorationLayout = null;
let explorationRegion = "Branch";
let explorationSelectedSystem = null;
async function loadExploration(){
  try {
    [explorationSystems, explorationSignatures, explorationLayout] = await Promise.all([invoke("get_exploration_systems"),invoke("get_exploration_signatures"),invoke("get_exploration_layout",{region:explorationRegion}).catch(()=>null)]);
    renderExploration();
  } catch(error) { notice("Exploration could not load: "+String(error),true); }
}
function renderExplorationMap(){
  const host=$("exploration-map");
  const layout=explorationLayout;
  if(!layout||!Array.isArray(layout.nodes)||!layout.nodes.length){
    host.innerHTML='<div class="muted">Regional geometry is unavailable for '+esc(explorationRegion)+'.</div>';
    return;
  }
  const live=new Map(explorationSystems.filter(s=>s.region===explorationRegion).map(s=>[Number(s.system_id),s]));
  const edges=(layout.edges||[]).map(e=>{
    const [from,to,x1,y1,x2,y2,kind]=e;
    const cls=["j","jc","jr","jx","jxc","jxr","jb"].includes(kind)?kind:"j";
    const stroke=cls==="jc"||cls==="jxc"?"#dd0000":cls==="jr"||cls==="jxr"?"#800080":"#8b98a8";
    const width=["jx","jxc","jxr","jb"].includes(cls)?2.5:1;
    return '<line class="exploration-gate '+cls+'" x1="'+Number(x1)+'" y1="'+Number(y1)+'" x2="'+Number(x2)+'" y2="'+Number(y2)+'" stroke="'+stroke+'" stroke-width="'+width+'"/>';
  }).join("");
  const nodes=layout.nodes.map(n=>{
    const [id,name,x,y,fill,rect,extra]=n;
    const [rx,ry,rw,rh]=rect;
    const system=live.get(Number(id));
    const status=!system?"external":system.permanently_excluded?"excluded":system.explored?"explored":"unexplored";
    const color=status==="explored"?"#536a55":status==="excluded"?"#7e3036":status==="external"?"#292f39":String(fill||"#303b48");
    const safe=esc(name);
    const label=extra?'<text class="exploration-map-extra" x="'+(rx+rw/2)+'" y="'+(ry+18.5)+'" text-anchor="middle">'+esc(extra)+'</text>':"";
    return '<g class="exploration-map-node '+status+'" data-system-id="'+(system?Number(id):"")+'" transform="translate('+Number(x)+' '+Number(y)+')"><rect x="'+rx+'" y="'+ry+'" width="'+rw+'" height="'+rh+'" rx="8" fill="'+color+'" stroke="'+(status==="explored"?"#8ba58c":status==="excluded"?"#c45c62":"#8793a1")+'"/><text x="'+(rx+rw/2)+'" y="'+(ry+10.5)+'" text-anchor="middle">'+safe+'</text>'+label+'</g>';
  }).join("");
  host.innerHTML='<svg class="exploration-map-svg" viewBox="0 0 1024 768" role="img" aria-label="'+esc(explorationRegion)+' regional system map"><rect width="1024" height="768" fill="#101720"/><g>'+edges+'</g><g>'+nodes+'</g></svg>';
}
$("exploration-map")?.addEventListener("click",event=>{
  const node=event.target.closest("[data-system-id]");
  if(!node?.dataset.systemId)return;
  explorationSelectedSystem=Number(node.dataset.systemId);
  renderExploration();
});
function renderExploration(){
  renderExplorationMap();
  const rows=explorationSystems.filter(s=>s.region===explorationRegion).sort((a,b)=>a.system_name.localeCompare(b.system_name));
  $("exploration-systems-table").innerHTML=rows.length?rows.map(s=>'<tr><td>'+esc(s.system_name)+'</td><td><span class="pill">'+(s.permanently_excluded?'Excluded':s.explored?'Explored':'Unexplored')+'</span></td><td>'+esc(date(s.last_scanned_at))+'</td><td>'+esc(s.notes)+'</td><td><button class="text-button" data-explore-toggle="'+s.system_id+'">Toggle explored</button> <button class="text-button" data-explore-select="'+s.system_id+'">Signatures</button></td></tr>').join(""):'<tr><td colspan="5" class="muted">No '+esc(explorationRegion)+' system records have been imported yet.</td></tr>';
  const selected=explorationSystems.find(s=>s.system_id===explorationSelectedSystem);
  $("exploration-selected-title").textContent=selected?selected.system_name:"Select a system";
  const signatures=explorationSignatures.filter(s=>s.system_id===explorationSelectedSystem);
  $("exploration-signatures-table").innerHTML=signatures.length?signatures.map(s=>'<tr><td>'+esc(s.signature_id)+'</td><td>'+esc(s.group_name)+'</td><td>'+esc(s.signature_type)+'</td><td>'+esc(s.name)+'</td><td>'+esc(s.wormhole_type)+'</td><td>'+esc(s.connection_system)+'</td><td>'+esc(date(s.last_scanned_at))+'</td></tr>').join(""):'<tr><td colspan="7" class="muted">No signatures saved for this system.</td></tr>';
}
$("exploration-region-tabs")?.addEventListener("click",event=>{const b=event.target.closest("[data-region]");if(!b)return;explorationRegion=b.dataset.region;invoke("get_exploration_layout",{region:explorationRegion}).then(layout=>{explorationLayout=layout;renderExploration();}).catch(error=>notice("Regional map could not load: "+String(error),true));$("exploration-region-tabs").querySelectorAll("button").forEach(x=>x.classList.toggle("active",x===b));renderExploration();});
$("exploration-systems-table")?.addEventListener("click",async event=>{const toggle=event.target.closest("[data-explore-toggle]");const select=event.target.closest("[data-explore-select]");if(select){explorationSelectedSystem=Number(select.dataset.exploreSelect);renderExploration();return;}if(toggle){try{explorationSystems=await invoke("toggle_exploration_system",{systemId:Number(toggle.dataset.exploreToggle)});renderExploration();}catch(error){notice(String(error),true);}}});
$("exploration-refresh")?.addEventListener("click",loadExploration);
