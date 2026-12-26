import type { Snapshot } from "../api/types";
import type { Resource } from "../api/resources";

export function seedResources(snapshot: Snapshot, scenario: string) {
  const projects = Object.values(snapshot.state.projects);
  const project = snapshot.state.projects.agendar;
  if (!project) return;
  const at=snapshot.state.evaluated_at;
  const session=Object.keys(project.sessions)[0] ?? null;
  const base: Resource={
    label:"Team subscription", window:"week", unit:"%", access:"CLI", capability:"Review",
    revision:"01J00000000000000000000001", mode:"adaptive", session,
    planned:25000,limit:40000,actual:2500,stale:false,overallocated:false,
    observation:{at,reset:new Date(Date.parse(at)+86400000).toISOString(),source:"CLI",confidence:"measured",remaining:77500,unassigned_delta:2500},
    conflicts:[],adjustment:"applied",history:[],
  };
  const rows:Record<string,Resource>={};
  if (scenario==="simple" || scenario==="mixed" || scenario==="shared") rows["team-week"]=base;
  if (scenario==="mixed") {
    rows["team-short"]={...base,window:"five_hours",actual:null,observation:{...base.observation!,reset:new Date(Date.parse(at)+3600000).toISOString(),remaining:99000,unassigned_delta:null}};
    rows["api"]={...base,label:"API",unit:"USD",window:"lifetime",observation:null};
  }
  if (scenario==="compute") {
    rows["cloud"]={...base,label:"Colab GPU",unit:"CU",window:"lifetime",observation:null};
    rows["local"]={...base,label:"Local GPU",unit:"GPU h",window:"lifetime",observation:null};
  }
  if (scenario==="custom") rows["lab"]={...base,label:"实验室跨区域共享自定义推理与渲染资源",unit:"batch",planned:null,actual:null,limit:null,observation:null,stale:true};
  if (scenario==="conflict") rows["team-week"]={...base,conflicts:["01J00000000000000000000002"],
    history:[{id:"01J00000000000000000000002",at,session,conflict:true,change:{reason:"Alternate plan",action:{kind:"allocate",planned:35000}}}]};
  if (scenario==="shared") {
    for (const p of projects.filter(p=>p!==project).slice(0,9)) p.resources={"team-week":{...base,session:null,overallocated:true}};
    base.overallocated=true;
  }
  if (scenario==="accounts") {
    const now=Date.parse(at), hour=3600000;
    const add=(id:string,label:string,window:Resource["window"],capability:string,remaining:number|null,reset:number|null,more:Partial<Resource>={})=>{
      rows[id]={...base,label,window,capability,unit:"percent",access:"subscription",mode:"observe",planned:null,limit:null,actual:null,adjustment:null,
        observation:remaining===null?null:{at:new Date(now-20*60000).toISOString(),reset:reset===null?null:new Date(now+reset*hour).toISOString(),source:"CodexBar",confidence:"measured",remaining,unassigned_delta:null},
        history:[{id:base.revision,at,session,conflict:false,change:{reason:"Owner asked to register",action:{kind:"declare",unit:"percent"}}}],...more};
    };
    add("claude-main-week","Claude subscription week","week","Claude models",72000,53);
    add("claude-main-5h","Claude subscription 5h","five_hours","Claude models",null,null);
    add("claude-main-week-fable","Claude subscription week, Fable only","week","Fable models",99000,53);
    add("codex-main-5h","Codex subscription (Plus) 5h","five_hours","GPT models via Codex",94000,.6);
    add("codex-main-week","Codex subscription (Plus) week","week","GPT models via Codex",99000,163,{mode:"adaptive",limit:40000,planned:25000,actual:12000,adjustment:"applied"});
    add("antigravity-gemini-week","Antigravity Gemini week","week","Gemini models",0,80);
    add("antigravity-claude-5h","Antigravity Claude 5h","five_hours","Claude models via Antigravity",100000,null);
    add("antigravity-claude-week","Antigravity Claude week","week","Claude models via Antigravity",8000,15);
    add("zai-main-5h","GLM Pro 5h","five_hours","GLM models",68000,-.2,{stale:true});
    add("deepseek-main-balance","DeepSeek API balance","lifetime","DeepSeek models",12500,null,{unit:"CNY",access:"api"});
    rows["old-meter"]={...rows["claude-main-5h"]!,label:"Old meter",removed:true};
    const second=projects.find(p=>p!==project && !p.summary.archived);
    if (second) second.resources={"claude-main-week":{...rows["claude-main-week"]!,limit:20000,planned:15000,actual:3000,mode:"propose"}};
  }
  project.resources=rows;
  const pending=Object.values(project.deliveries).find(d=>d.review==="pending" && !d.superseded_by && d.node==="core/receipt-free");
  if (pending && project.stats && scenario==="mixed") {
    project.stats.delivery_usage={[pending.id]:{first_ms:3600000,accepted_ms:null,actual:{"team-week":2500}}};
  }
}
