const p = []; for (let i = 0; i < 300000; i++) p.push(`item-${i}`);
const s = p.join(","); const u = s.toUpperCase(); console.log(s.length, u.includes("ITEM-299999"), s.split(",").length);
