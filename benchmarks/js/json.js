const rs = []; for (let i = 0; i < 100000; i++) rs.push({ id: i, name: `user${i}`, score: (i % 100) * 0.5, tags: ["a", "b"] });
console.log(JSON.stringify(rs).length);
